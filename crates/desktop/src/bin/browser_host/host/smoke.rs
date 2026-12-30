//! Native endpoint smoke test. No user profile, external site, or live clipboard is used.
use super::*;
use crate::host::{gpu_smoke_requested, private_compositor};
use radiance_browser::webkit::{WebView, prelude::*};
use radiance_desktop::browser_bridge::{self as bridge, BrowserFrame};
use radiance_platform::{offscreen::DisplaySocket, process::ipc};
use std::process::{Command, Stdio};
use std::{
    cell::RefCell,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};

// GTK initializes its process-wide display once. Re-exec this test with a private
// child environment instead of mutating the shared test process or using the user's display.
fn configure_test(cmd: &mut Command, display: &DisplaySocket) {
    let root = display.path().parent().unwrap();
    cmd.env("WAYLAND_DISPLAY", display.path())
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env("GDK_BACKEND", "wayland")
        .env("GTK_IM_MODULE", "wayland")
        .env("GSK_RENDERER", "cairo")
        .env("WEBKIT_DISABLE_DMABUF_RENDERER", "1")
        .env("GDK_DEBUG", "no-portals")
        .env("GTK_A11Y", "none")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("XDG_STATE_HOME", root.join("state"));
    if gpu_smoke_requested() {
        cmd.env("GSK_RENDERER", "gl")
            .env_remove("WEBKIT_DISABLE_DMABUF_RENDERER");
    }
}
#[path = "../../../test_support/keyring.rs"]
mod keyring;

fn isolated(name: &str) -> bool {
    if matches!(
        name,
        "external_chrome::active_pin_seed_stays_dormant_until_selected"
            | "profile_release::native_persistent_upload_chooser_releases_profile"
            | "pinned::pinned_tabs_hibernate_restore_and_open_blank"
            | "hover_card::tab_hover_card_shows_domain_and_shared_memory_without_restoring_pin"
    ) {
        keyring::assert_isolated();
    }
    if std::env::var("RADIANCE_PRIVATE_PANE_TEST").as_deref() == Ok(name) {
        return false;
    }
    let socket = DisplaySocket::new().unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    configure_test(&mut cmd, &socket);
    if name.starts_with("external_chrome::") {
        cmd.env("GSETTINGS_BACKEND", "memory")
            .env("XDG_RUNTIME_DIR", socket.path().parent().unwrap());
    }
    if name == "accessibility::concealed_pane_hides_semantics_without_unmapping" {
        // GTK's in-process test accessibility backend requires no AT-SPI bus.
        cmd.env("GTK_A11Y", "test").env("G_DEBUG", "fatal-warnings");
    }
    if matches!(
        name,
        "focus_and_frame_lifecycle_during_appearance_changes"
            | "full_view_scrollbars_keep_positive_geometry"
            | "new_tab_welcome_and_footer_fit_native_panes"
            | "tab_underline_layout_keeps_selection_and_geometry"
    ) {
        // GTK warnings in this regression test must be failures, not hidden logs.
        cmd.env("G_DEBUG", "fatal-warnings");
    }
    assert!(
        cmd.env("RADIANCE_PRIVATE_PANE_TEST", name)
            .arg("--exact")
            .arg(format!("host::window::smoke::{name}"))
            .arg("--ignored")
            .arg("--nocapture")
            .status()
            .unwrap()
            .success()
    );
    true
}

// Native WebKit may release its network-session resources asynchronously.
// A test must keep pumping GTK until encrypted storage is actually unmounted.
fn retire_encrypted_host(host: &Rc<Host>, root: &std::path::Path) {
    host.retire();
    wait_for("encrypted browser storage drained", || {
        radiance_platform::browser_storage::vaults_drained()
    });
    assert_profile_unmounted(root);
    host.window.destroy();
}

fn assert_profile_unmounted(root: &std::path::Path) {
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap();
    assert!(
        !mountinfo.lines().any(|line| {
            line.split_whitespace().nth(4).is_some_and(|mount| {
                std::path::Path::new(mount).starts_with(root.join("browser-profiles"))
            })
        }),
        "native retirement left an unlocked profile mounted"
    );
}

const WAIT: Duration = Duration::from_secs(60);

fn wait_for(label: &str, mut ready: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let started = Instant::now();
    loop {
        // Bound dispatch work so continuous frame events cannot starve assertions.
        for _ in 0..32 {
            if !context.pending() {
                break;
            }
            context.iteration(false);
        }
        if ready() {
            return;
        }
        assert!(started.elapsed() < WAIT, "Timed out: {label}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn descendants(widget: &gtk::Widget, result: &mut Vec<gtk::Widget>) {
    result.push(widget.clone());
    let mut child = widget.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        descendants(&widget, result);
    }
}

// Inspect only process identities and ancestry, never their arguments or
// environment. A private browser context must not retain idle WebKit helpers.
fn webkit_children() -> Vec<u32> {
    let mut processes = std::collections::HashMap::new();
    for entry in std::fs::read_dir("/proc")
        .expect("Linux process table")
        .flatten()
    {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((name, tail)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = tail.split_whitespace();
        let Some(state) = fields.next() else {
            continue;
        };
        let Some(parent) = fields.next().and_then(|field| field.parse::<u32>().ok()) else {
            continue;
        };
        let name = name.split_once('(').map_or("", |(_, name)| name);
        processes.insert(pid, (parent, name.starts_with("WebKit") && state != "Z"));
    }
    let self_pid = std::process::id();
    processes
        .iter()
        .filter_map(|(&pid, &(_, is_webkit))| {
            if !is_webkit {
                return None;
            }
            let mut ancestor = pid;
            while let Some(&(parent, _)) = processes.get(&ancestor) {
                if parent == self_pid {
                    return Some(pid);
                }
                if parent == 0 || parent == ancestor {
                    break;
                }
                ancestor = parent;
            }
            None
        })
        .collect()
}

fn named(host: &Host, name: &str) -> Vec<gtk::Widget> {
    let mut widgets = Vec::new();
    descendants(host.panel.widget().upcast_ref(), &mut widgets);
    widgets.retain(|widget| widget.widget_name() == name);
    widgets
}

fn active_web(host: &Host) -> Option<WebView> {
    named(host, "radiance-browser-webview")
        .into_iter()
        .find(|widget| widget.is_mapped())
        .and_then(|widget| widget.downcast::<WebView>().ok())
}

struct Fixture {
    url: String,
    file_url: String,
    file_requests: Arc<AtomicUsize>,
    startup_requests: Arc<AtomicUsize>,
    popup_requests: Arc<AtomicUsize>,
    raw_subframe_requests: Arc<AtomicUsize>,
    raw_main_requests: Arc<AtomicUsize>,
    stopped: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
    file_server: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("local fixture server");
        let url = format!("http://{}/", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        // A different port is a different origin but belongs to the same
        // schemeful site. Require the host cookie on the file endpoint.
        let files = TcpListener::bind("127.0.0.1:0").expect("file fixture server");
        files.set_nonblocking(true).unwrap();
        let file_url = format!(
            "http://{}/session-download?signature=fixture",
            files.local_addr().unwrap()
        );
        let file_stop = stopped.clone();
        let file_requests = Arc::new(AtomicUsize::new(0));
        let requests = file_requests.clone();
        let file_server = thread::spawn(move || {
            while !file_stop.load(Ordering::Acquire) {
                match files.accept() {
                    Ok((mut socket, _)) => {
                        let _ = socket.set_read_timeout(Some(Duration::from_secs(1)));
                        let _ = socket.set_write_timeout(Some(Duration::from_secs(1)));
                        let mut request = Vec::new();
                        while request.len() < 4096 && !request.ends_with(b"\r\n\r\n") {
                            let mut byte = [0u8];
                            if socket.read_exact(&mut byte).is_err() {
                                break;
                            }
                            request.push(byte[0]);
                        }
                        let headers = String::from_utf8_lossy(&request).to_ascii_lowercase();
                        if headers
                            .lines()
                            .next()
                            .is_some_and(|line| line.contains("/session-download"))
                        {
                            requests.fetch_add(1, Ordering::SeqCst);
                        }
                        // The direct-menu control is a public, signed synthetic
                        // fixture; it must not depend on the legacy cookie handoff.
                        let response: &[u8] = if headers
                            .starts_with("get /session-download?signature=direct-fixture ")
                            || (headers.starts_with("get /session-download?signature=fixture ")
                                && headers.contains("cookie: radiance_fixture=authenticated")
                                && headers.contains("referer: http://"))
                        {
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture.bin\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                        } else {
                            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        };
                        let _ = socket.write_all(response);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
        });
        let destination = file_url.clone();
        let startup_requests = Arc::new(AtomicUsize::new(0));
        let startup_count = startup_requests.clone();
        let popup_requests = Arc::new(AtomicUsize::new(0));
        let popup_count = popup_requests.clone();
        let raw_subframe_requests = Arc::new(AtomicUsize::new(0));
        let raw_subframe_count = raw_subframe_requests.clone();
        let raw_main_requests = Arc::new(AtomicUsize::new(0));
        let raw_main_count = raw_main_requests.clone();
        let server = thread::spawn(move || {
            const HTML: &str = r#"<!doctype html>
<html><head><title>Radiance Wayland fixture</title><meta name="viewport" content="width=device-width, initial-scale=1">
<style>
html,body{margin:0;background:#edf3f6;color:#182e3e;font:16px system-ui,sans-serif}
body{min-height:2000px}
header{border-top:8px solid #176e8b;padding:28px 24px;background:#f8fbfc;border-bottom:1px solid #c5d5dd}
h1{font-size:26px;margin:0 0 8px}
p{margin:0;line-height:1.5}
main{margin:24px;max-width:730px}
.card{padding:20px;background:#fff;border:1px solid #c5d5dd;border-radius:10px}
label{display:block;font-weight:600;margin-bottom:8px}
input{max-width:100%;padding:8px;border:1px solid #9ab1be;border-radius:4px}
button{padding:8px 12px;background:#176e8b;color:white;border:0;border-radius:4px}
.note{margin-top:16px;font-size:14px;color:#425e6d}
.marker{position:fixed;right:12px;bottom:12px;width:36px;height:28px;background:#d12f85}
</style></head><body>
<header><h1>Local browser test</h1><p>Native WebKitGTK, private session and responsive layout.</p></header>
<main><section class="card"><label for="entry">Synthetic input</label>
<input id="entry" placeholder="Type here"> <button id="action" onclick="this.textContent='clicked'">click</button>
<a id="handoff" href="/handoff">Download fixture</a><p class="note">This local page does not access external services.</p></section></main>
<div class="marker" aria-hidden="true"></div></body></html>"#;
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        let _ = socket.set_read_timeout(Some(Duration::from_secs(1)));
                        let _ = socket.set_write_timeout(Some(Duration::from_secs(1)));
                        let mut request = [0; 4096];
                        if socket.read(&mut request).is_ok_and(|size| size > 0) {
                            if request.starts_with(b"GET /first-document ") {
                                let body = r#"<!doctype html><title>pending</title><script>
                                const probe = path => fetch(path).then(
                                    r => r.ok ? 'allowed' : 'error', () => 'blocked');
                                Promise.all([probe('/filter-coherence-token'), probe('/control')])
                                    .then(results => document.title = results.join(','));
                                </script>"#;
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /filter-coherence-token ") {
                                startup_count.fetch_add(1, Ordering::SeqCst);
                            }
                            if request.starts_with(b"GET /profile-upload ") {
                                let body = r#"<!doctype html><html><head><title>Profile upload fixture</title>
                                <style>html,body{background:#edf3f6}input{display:block;width:300px;height:36px;margin:20px}</style>
                                </head><body><input id="single" type="file"></body></html>"#;
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /profile-worker.js ") {
                                let script = "self.addEventListener('fetch', () => {});";
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}",
                                    script.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /tab-icon-red.png ")
                                || request.starts_with(b"GET /tab-icon-green.png ")
                            {
                                const RED: &[u8] = &[
                                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82,
                                    0, 0, 0, 64, 0, 0, 0, 64, 8, 2, 0, 0, 0, 37, 11, 230, 137, 0,
                                    0, 0, 123, 73, 68, 65, 84, 120, 156, 237, 207, 81, 9, 0, 32,
                                    20, 192, 192, 151, 198, 4, 246, 175, 97, 29, 67, 248, 113, 8,
                                    131, 5, 184, 205, 89, 251, 235, 134, 11, 26, 208, 130, 6, 180,
                                    160, 1, 45, 104, 64, 11, 26, 208, 130, 6, 180, 160, 1, 45, 104,
                                    64, 11, 26, 208, 130, 6, 180, 160, 1, 45, 104, 64, 11, 26, 208,
                                    130, 6, 180, 160, 1, 45, 104, 64, 11, 26, 208, 130, 6, 180,
                                    160, 1, 45, 104, 64, 11, 26, 208, 130, 6, 180, 160, 1, 45, 104,
                                    64, 11, 26, 208, 130, 6, 180, 160, 1, 45, 104, 64, 11, 26, 208,
                                    130, 6, 180, 160, 1, 45, 120, 236, 2, 84, 169, 17, 30, 178,
                                    236, 3, 79, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
                                ];
                                const GREEN: &[u8] = &[
                                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82,
                                    0, 0, 0, 64, 0, 0, 0, 64, 8, 2, 0, 0, 0, 37, 11, 230, 137, 0,
                                    0, 0, 122, 73, 68, 65, 84, 120, 156, 237, 207, 81, 9, 0, 32,
                                    20, 192, 192, 151, 197, 90, 230, 180, 159, 33, 252, 56, 132,
                                    193, 2, 220, 102, 157, 253, 117, 195, 5, 13, 104, 65, 3, 90,
                                    208, 128, 22, 52, 160, 5, 13, 104, 65, 3, 90, 208, 128, 22, 52,
                                    160, 5, 13, 104, 65, 3, 90, 208, 128, 22, 52, 160, 5, 13, 104,
                                    65, 3, 90, 208, 128, 22, 52, 160, 5, 13, 104, 65, 3, 90, 208,
                                    128, 22, 52, 160, 5, 13, 104, 65, 3, 90, 208, 128, 22, 52, 160,
                                    5, 13, 104, 65, 3, 90, 208, 128, 22, 52, 160, 5, 13, 104, 65,
                                    3, 90, 208, 128, 22, 60, 118, 1, 170, 117, 33, 30, 50, 204,
                                    139, 191, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
                                ];
                                let body = if request.starts_with(b"GET /tab-icon-red.png ") {
                                    RED
                                } else {
                                    GREEN
                                };
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = socket.write_all(body);
                                continue;
                            }
                            if request.starts_with(b"GET /favicon.ico ") {
                                let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                                continue;
                            }
                            if request.starts_with(b"GET /tab-icon-page-red ")
                                || request.starts_with(b"GET /tab-icon-page-green ")
                                || request.starts_with(b"GET /tab-icon-page-none ")
                            {
                                thread::sleep(Duration::from_millis(2500));
                                let icon = if request.starts_with(b"GET /tab-icon-page-red ") {
                                    "<link rel='icon' href='/tab-icon-red.png'>"
                                } else if request.starts_with(b"GET /tab-icon-page-green ") {
                                    "<link rel='icon' href='/tab-icon-green.png'>"
                                } else {
                                    ""
                                };
                                let body = format!(
                                    "<!doctype html><title>Example</title>{icon}<p>Local example</p>"
                                );
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /middle-test ") {
                                let body = "<!doctype html><title>Middle click fixture</title><a id='middle-plain' href='/middle-plain' style='display:block;margin:30px;width:160px;height:40px'>Middle click</a><a id='middle-blank' href='/middle-blank' target='_blank' style='display:block;margin:30px;width:160px;height:40px'>Blank target</a>";
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /pin-busy ") {
                                let body = "<!doctype html><title>Busy pin fixture</title><img src='/pin-slow-image'><form method='post' action='/pin-post'><button>Submit</button></form>";
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /pin-slow-image ") {
                                thread::sleep(Duration::from_secs(5));
                                let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                                continue;
                            }
                            if request.starts_with(b"POST /pin-post ") {
                                let body = "<!doctype html><title>POST pin fixture</title><p>Non-idempotent response</p>";
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /denyallow-script ") {
                                let body =
                                    b"window.executedScripts = (window.executedScripts || 0) + 1;";
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = socket.write_all(body);
                                continue;
                            }
                            if request.starts_with(b"GET /popup-hop ") {
                                let _ = socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /popup-ad\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                                continue;
                            }
                            if request.starts_with(b"GET /popup-ad ") {
                                popup_count.fetch_add(1, Ordering::SeqCst);
                            }
                            if request.starts_with(b"GET /handoff ") {
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 302 Found\r\nLocation: {destination}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /raw-download-page ") {
                                let body = r#"<!doctype html><title>Raw binary download fixture</title><body style="padding:24px;background:#edf3f6"><iframe src="/raw-download-subframe.bin" hidden></iframe><a id="raw-download" style="display:inline-block;padding:12px;background:#176e8b;color:white" href="/raw-sdk.tar.bz2">Download SDK tar.bz2</a></body>"#;
                                let _ = write!(
                                    socket,
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                continue;
                            }
                            if request.starts_with(b"GET /raw-download-subframe.bin ")
                                || request.starts_with(b"GET /raw-sdk.tar.bz2 ")
                            {
                                if request.starts_with(b"GET /raw-download-subframe.bin ") {
                                    raw_subframe_count.fetch_add(1, Ordering::SeqCst);
                                } else {
                                    raw_main_count.fetch_add(1, Ordering::SeqCst);
                                }
                                // Deliberately omit Content-Disposition: the server
                                // relies on the browser's unsupported-MIME policy.
                                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 5\r\nConnection: close\r\n\r\nBZh9\x00");
                                continue;
                            }
                            if request.starts_with(b"GET /download ") {
                                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture.bin\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
                                continue;
                            }
                            let _ = write!(
                                socket,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: radiance_fixture=authenticated; HttpOnly; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                HTML.len(),
                                HTML
                            );
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url,
            file_url,
            file_requests,
            startup_requests,
            popup_requests,
            raw_subframe_requests,
            raw_main_requests,
            stopped,
            server: Some(server),
            file_server: Some(file_server),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        if let Some(server) = self.file_server.take() {
            let _ = server.join();
        }
    }
}

fn javascript(web: &WebView, script: &str) -> String {
    let result = Rc::new(RefCell::new(None));
    let callback = result.clone();
    web.evaluate_javascript(
        script,
        None,
        None,
        None::<&gio::Cancellable>,
        move |value| {
            callback.replace(Some(value.map(|value| value.to_str().to_string())));
        },
    );
    wait_for("WebKit JavaScript", || result.borrow().is_some());
    result
        .borrow_mut()
        .take()
        .unwrap()
        .expect("JavaScript value")
}

fn assert_private_native(host: &Host, web: &WebView) {
    assert_eq!(host.panel.widget().root().unwrap(), web.root().unwrap());
    assert!(
        web.native()
            .unwrap()
            .surface()
            .unwrap()
            .type_()
            .name()
            .contains("Wayland")
    );
    assert_eq!(
        gtk::prelude::WidgetExt::display(&host.window)
            .name()
            .as_str(),
        std::env::var("WAYLAND_DISPLAY").unwrap()
    );
}

fn button(host: &Host, name: &str) -> gtk::Button {
    named(host, name)
        .into_iter()
        .find(WidgetExt::is_mapped)
        .unwrap()
        .downcast()
        .unwrap()
}

// The home and live cards share the outer chrome bounds; the web toolbar
// and page share the card's inner content bounds.
fn assert_browser_insets(host: &Host, name: &str, horizontal: f32, bottom: f32, loaded: bool) {
    wait_for("shared browser insets", || {
        let root = host.panel.widget();
        let width = root.width() as f32;
        let height = root.height() as f32;
        let bounds = |widget_name: &str| {
            named(host, widget_name)
                .into_iter()
                .find(WidgetExt::is_mapped)
                .and_then(|widget| widget.compute_bounds(&host.window))
        };
        let aligned = |widget_name: &str, left: f32, right: f32| {
            bounds(widget_name).is_some_and(|b| {
                (b.x() - left).abs() <= 1.5 && (b.x() + b.width() - (width - right)).abs() <= 1.5
            })
        };
        for widget_name in [
            "radiance-browser-header",
            "radiance-browser-hatch",
            "radiance-browser-viewer",
        ] {
            if !aligned(widget_name, horizontal, horizontal) {
                return false;
            }
        }
        let scale = host.text_scale.get();
        let regular = width / scale >= 640.;
        let (inset, vertical, accent) = if loaded {
            (
                if regular { 19. } else { 8. } * scale,
                if regular { 19. } else { 8. } * scale,
                4. * scale,
            )
        } else {
            (0., 0., 0.)
        };
        for widget_name in ["radiance-browser-content", name] {
            if !aligned(widget_name, horizontal + accent + inset, horizontal + inset) {
                return false;
            }
        }
        if loaded {
            for widget_name in ["radiance-browser-toolbar", "radiance-browser-toolbar-hatch"] {
                if !aligned(widget_name, horizontal + accent + inset, horizontal + inset) {
                    return false;
                }
            }
        } else if bounds("radiance-browser-toolbar-hatch").is_some() {
            return false;
        }
        let Some(viewer) = bounds("radiance-browser-viewer") else {
            return false;
        };
        let Some(content) = bounds(name) else {
            return false;
        };
        if (viewer.y() + viewer.height() - (height - bottom)).abs() > 1.5
            || (content.y() + content.height() - (height - bottom - vertical)).abs() > 1.5
        {
            return false;
        }
        if loaded {
            let Some(toolbar) = bounds("radiance-browser-toolbar") else {
                return false;
            };
            let Some(hatch) = bounds("radiance-browser-toolbar-hatch") else {
                return false;
            };
            let tab_hatch = named(host, "radiance-browser-hatch")[0].height();
            let toolbar_hatch = named(host, "radiance-browser-toolbar-hatch")[0].height();
            if (toolbar.y() - viewer.y() - vertical).abs() > 1.5
                || tab_hatch != toolbar_hatch
                || hatch.y() < toolbar.y() + toolbar.height()
                || content.y() < hatch.y() + hatch.height()
            {
                return false;
            }
        }
        true
    });
}

fn capture(host: &Host, name: &str) {
    capture_when(host, name, |_| true);
}

fn capture_when(host: &Host, name: &str, accept: impl Fn(&BrowserFrame) -> bool) {
    host.panel.widget().queue_draw();
    let mut result = None;
    let expect_page = matches!(name, "compact-web" | "split" | "expanded");
    wait_for("composited browser pixels", || {
        if let Some(frame) = host.sink.take_frame() {
            if frame.width != host.window.width() as u32
                || frame.height != host.window.height() as u32
            {
                return false;
            }
            if !accept(&frame) {
                host.panel.widget().queue_draw();
                return false;
            }
            if expect_page {
                let Some(web) = active_web(host) else {
                    return false;
                };
                let Some(bounds) = web.compute_bounds(&host.window) else {
                    return false;
                };
                let y = (bounds.y() + bounds.height() * 0.75) as usize;
                for x in [
                    (bounds.x() + 20.) as usize,
                    (bounds.x() + bounds.width() - 20.) as usize,
                ] {
                    if x >= frame.width as usize || y >= frame.height as usize {
                        return false;
                    }
                    let offset = (y * frame.width as usize + x) * 4;
                    if !frame
                        .rgba
                        .get(offset..offset + 3)
                        .is_some_and(|rgb| rgb.iter().all(|c| *c > 190))
                    {
                        return false;
                    }
                }
                // The fixture has a fixed marker near its lower-right corner.
                // A stale WebKit buffer can be smaller than its new allocation
                // even when the surrounding GTK card is already positioned.
                let marker_x = (bounds.x() + bounds.width() - 30.) as usize;
                let marker_y = (bounds.y() + bounds.height() - 22.) as usize;
                if marker_x >= frame.width as usize || marker_y >= frame.height as usize {
                    return false;
                }
                let marker = (marker_y * frame.width as usize + marker_x) * 4;
                if frame.rgba.get(marker..marker + 3) != Some(&[209, 47, 133]) {
                    host.panel.widget().queue_draw();
                    return false;
                }
                // A stale WebKit subsurface can momentarily extend outside its
                // updated allocation. Wait for the actual shell gutters too.
                let colors = radiance_desktop::theme::Appearance::Dark.colors();
                let Some(card) = named(host, "radiance-browser-viewer")
                    .into_iter()
                    .find(WidgetExt::is_mapped)
                    .and_then(|w| w.compute_bounds(&host.window))
                else {
                    return false;
                };
                let right = card.x() + card.width();
                let bottom = card.y() + card.height();
                for (x, y) in [
                    ((card.x() / 2.) as usize, y),
                    (((right + frame.width as f32) / 2.) as usize, y),
                    (
                        (card.x() + card.width() / 2.) as usize,
                        ((bottom + frame.height as f32) / 2.) as usize,
                    ),
                ] {
                    if x >= frame.width as usize || y >= frame.height as usize {
                        return false;
                    }
                    let offset = (y * frame.width as usize + x) * 4;
                    if frame.rgba.get(offset..offset + 3) != Some(colors.background.as_slice()) {
                        return false;
                    }
                }
                let x = (card.x() + 1.) as usize;
                let offset = (y * frame.width as usize + x) * 4;
                if frame.rgba.get(offset..offset + 3) != Some(colors.bar.as_slice()) {
                    return false;
                }
                let x = ((bounds.x() + card.x() + 4.) / 2.) as usize;
                let offset = (y * frame.width as usize + x) * 4;
                if frame.rgba.get(offset..offset + 3) != Some(colors.panel.as_slice()) {
                    return false;
                }
            }
            if frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel != &frame.rgba[..4])
            {
                result = Some(frame);
            }
        }
        result.is_some()
    });
    let BrowserFrame {
        width,
        height,
        rgba,
        ..
    } = result.unwrap();
    assert_eq!(rgba.len(), width as usize * height as usize * 4);
    if let Some(directory) = std::env::var_os("RADIANCE_GTK_SMOKE_SNAPSHOT") {
        let texture = gtk::gdk::MemoryTexture::new(
            width as i32,
            height as i32,
            gtk::gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(rgba),
            width as usize * 4,
        );
        texture
            .save_to_png(std::path::PathBuf::from(directory).join(format!("radiance-{name}.png")))
            .unwrap();
    }
}

// Run the shipped binary, not an in-process simulation. Use the native layout
// measurement for the pointer position (themes, font sizes and locales can differ).
fn verify_wire(config: &Config, close: [f32; 2]) {
    let socket = DisplaySocket::new().unwrap();
    let exe = std::env::var_os("RADIANCE_BROWSER_HOST_TEST_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("radiance-browser-host")
        });
    let mut cmd = Command::new(exe);
    configure_test(&mut cmd, &socket);
    cmd.arg("--stdio-private").stderr(Stdio::inherit());
    if gpu_smoke_requested() {
        cmd.arg("--gpu");
    }
    let (mut child, mut io) = ipc::spawn(cmd).unwrap();
    io.reader
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    bridge::write_hello(&mut io.writer).unwrap();
    bridge::read_hello(&mut io.reader).unwrap();
    bridge::write_command(
        &mut io.writer,
        &HostCommand::Configure(Box::new(config.clone())),
    )
    .unwrap();
    let wait = |reader: &mut ipc::Endpoint, test: fn(&HostEvent) -> bool| {
        let start = Instant::now();
        loop {
            let e = bridge::read_event(&mut *reader).unwrap();
            assert!(
                !matches!(e, HostEvent::Failed(_)),
                "private browser failed: {e:?}"
            );
            if test(&e) {
                return;
            }
            assert!(start.elapsed() < WAIT, "unexpected browser event stream");
        }
    };
    wait(&mut io.reader, |e| matches!(e, HostEvent::Ready));
    bridge::write_command(
        &mut io.writer,
        &HostCommand::Viewport {
            size: config.size,
            scale: 1.,
            history_search: None,
        },
    )
    .unwrap();
    bridge::write_command(&mut io.writer, &HostCommand::Present).unwrap();
    wait(
        &mut io.reader,
        |e| matches!(e,HostEvent::BrowserFrame(f) if !f.rgba.is_empty() && f.rgba.as_chunks::<4>().0.iter().any(|pixel|pixel!=&f.rgba[..4])),
    );
    for ev in [
        BrowserInput::Focus(true),
        BrowserInput::Pointer(Some(close)),
        BrowserInput::Button {
            button: 1,
            pressed: true,
        },
        BrowserInput::Button {
            button: 1,
            pressed: false,
        },
    ] {
        bridge::write_command(&mut io.writer, &HostCommand::Input(ev)).unwrap();
    }
    wait(&mut io.reader, |e| matches!(e, HostEvent::LastTabClosed));
    bridge::write_command(&mut io.writer, &HostCommand::Retire).unwrap();
    wait(&mut io.reader, |e| matches!(e, HostEvent::Retired));
    wait(&mut io.reader, |e| matches!(e, HostEvent::Drained));
    drop(io);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "browser helper did not exit");
        thread::sleep(Duration::from_millis(10));
    }
}
#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn live_panel_adopts_another_instances_filter_snapshot() {
    if !isolated("live_panel_adopts_another_instances_filter_snapshot") {
        exercise_filter_snapshot(false);
    }
}

#[test]
#[ignore = "requires private GTK WebKit and a loopback server"]
fn navigation_during_preload_protects_the_first_document() {
    if !isolated("navigation_during_preload_protects_the_first_document") {
        exercise_filter_snapshot(true);
    }
}

fn exercise_filter_snapshot(navigate_immediately: bool) {
    use radiance_browser::{FilterCatalog, FilterLanguage};
    use radiance_desktop::{
        i18n::{Language, LanguageId, LocaleResource},
        theme::Appearance,
    };
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.FilterCoherenceSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let root =
        glib::mkdtemp(std::env::temp_dir().join("radiance-filter-coherence-XXXXXX")).unwrap();
    let cache = root.join("browser-filters");
    std::fs::create_dir(&cache).unwrap();
    let publish = |hide: bool, checked_at: u64| {
        // Use validated synthetic public lists, all fresh, so neither startup
        // nor the reconciliation requires a subscription HTTP request.
        let mut lists = Vec::new();
        for (index, title) in [
            "EasyList",
            "EasyPrivacy",
            "EasyList Spanish",
            "uBlock filters",
            "uBlock filters – Badware risks",
            "uBlock filters – Privacy",
            "uBlock filters – Unbreak",
            "uBlock filters – Quick fixes",
        ]
        .into_iter()
        .enumerate()
        {
            let mut body = if index < 3 {
                "[Adblock Plus 2.0]\n".to_string()
            } else {
                String::new()
            };
            body.push_str(&format!("! Title: {title}\n! Expires: 1 day\n"));
            for n in 0..110 {
                body.push_str(&format!("||blocked-{index}-{n}.fixture.test^\n"));
            }
            if hide && index == 3 {
                body.push_str("/filter-coherence-token$xmlhttprequest\n/popup-ad$popup\n@@/popup-allowed$popup\n127.0.0.1##+js(aeld, click, popTrap)\n127.0.0.1##+js(aeld, click, appendChild)\n127.0.0.1##+js(acs, String.fromCharCode, atob)\n127.0.0.1##+js(aeld, click, legitimateListener)\n127.0.0.1#@#+js(aeld, click, legitimateListener)\n");
            }
            lists.push(serde_json::json!({"body":body,"etag":null,"modified":null,"checked_at":checked_at}));
        }
        let temp = cache.join("incoming.json");
        std::fs::write(&temp, serde_json::to_vec(&lists).unwrap()).unwrap();
        std::fs::rename(temp, cache.join("subscriptions-v1.json")).unwrap();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    publish(navigate_immediately, now);
    let initial = FilterCatalog::load(&cache, FilterLanguage::Spanish);
    assert!(initial.has_snapshot());
    let first_key = initial.content_key();
    let fixture = Fixture::new();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: Some(radiance_platform::process::ipc::path_bytes(&root)),
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    if navigate_immediately {
        // Submit before yielding to the GLib task that prepares protection.
        assert!(host.panel.installed_content_for_test().is_none());
        let entry = named(&host, "radiance-browser-new-tab-address")[0]
            .clone()
            .downcast::<gtk::Entry>()
            .unwrap();
        entry.set_text(&format!("{}first-document", fixture.url));
        entry.emit_activate();
        assert!(named(&host, "radiance-browser-webview").is_empty());
        host.command(HostCommand::Present);
        wait_for("initial document finished both probes", || {
            active_web(&host)
                .is_some_and(|web| web.title().is_some_and(|title| title.contains(',')))
        });
        let web = active_web(&host).unwrap();
        assert_eq!(host.panel.installed_content_for_test(), Some(first_key));
        assert_eq!(web.title().as_deref(), Some("blocked,allowed"));
        assert_eq!(fixture.startup_requests.load(Ordering::SeqCst), 0);
        host.retire();
        host.window.destroy();
        drop(web);
        drop(host);
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    host.command(HostCommand::Present);
    wait_for("native protection preloaded on blank tab", || {
        host.panel.installed_content_for_test() == Some(first_key)
    });
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("initial filter and local page", || {
        host.panel.installed_content_for_test() == Some(first_key)
            && active_web(&host).is_some_and(|web| {
                !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
            })
    });
    let web = active_web(&host).unwrap();
    // Changing the custom catalog, even under the same stable resource ID,
    // must relabel the chrome without reloading the page or cancelling filters.
    assert_eq!(
        javascript(&web, "window.localeMarker = 'preserved'"),
        "preserved"
    );
    let filter_token = host.panel.filter_cancel_for_test();
    for title in ["Custom browser locale", "Revised browser locale"] {
        config.language = Language::custom(
            LocaleResource::parse_custom(
                LanguageId::parse("custom-browser-smoke").unwrap(),
                &format!("browser_ui_new_tab_hint = {title:?}"),
            )
            .unwrap(),
        );
        host.command(HostCommand::Configure(Box::new(config.clone())));
        wait_for("updated browser label without loading", || {
            button(&host, "radiance-browser-add-tab")
                .tooltip_text()
                .as_deref()
                == Some(title)
        });
        assert_eq!(active_web(&host).as_ref(), Some(&web));
        assert_eq!(javascript(&web, "window.localeMarker"), "preserved");
        assert_eq!(host.panel.installed_content_for_test(), Some(first_key));
        assert!(Arc::ptr_eq(
            &filter_token,
            &host.panel.filter_cancel_for_test()
        ));
        assert!(!filter_token.load(Ordering::Relaxed));
    }
    config.language = Language::Spanish;
    host.command(HostCommand::Configure(Box::new(config)));
    assert!(Arc::ptr_eq(
        &filter_token,
        &host.panel.filter_cancel_for_test()
    ));
    let fetch_probe = |version: u8, expected: &str| {
        let script = format!(
            "window.coherence = 'pending'; fetch('/filter-coherence-token?v={version}').then(r=>window.coherence=r.ok?'allowed':'error',()=>window.coherence='blocked'); 'started'"
        );
        assert_eq!(javascript(&web, &script), "started");
        wait_for("native filter request result", || {
            javascript(&web, "window.coherence") != "pending"
        });
        assert_eq!(javascript(&web, "window.coherence"), expected);
    };
    let popup_click = |target: &str| {
        assert_eq!(
            javascript(
                &web,
                &format!(
                    r#"(() => {{
            document.querySelector('#popup-probe')?.remove();
            const button = document.createElement('button');
            button.id = 'popup-probe';
            button.textContent = 'Popup probe';
            Object.assign(button.style, {{position:'fixed',top:'160px',left:'80px',width:'160px',height:'50px',zIndex:99999}});
            button.onclick = () => {{ window.popupProbe = true; window.open('{target}', '_blank'); }};
            window.popupProbe = false;
            document.body.appendChild(button);
            return 'ready';
        }})()"#
                )
            ),
            "ready"
        );
        let bounds = web.compute_bounds(&host.window).unwrap();
        for input in [
            BrowserInput::Focus(true),
            BrowserInput::Pointer(Some([bounds.x() + 160., bounds.y() + 185.])),
            BrowserInput::Button {
                button: 1,
                pressed: true,
            },
            BrowserInput::Button {
                button: 1,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        wait_for("actual popup control clicked", || {
            javascript(&web, "String(window.popupProbe)") == "true"
        });
    };
    let count = || named(&host, "radiance-browser-tab").len();
    let close_popup = || {
        let buttons = named(&host, "radiance-browser-close-tab");
        buttons
            .last()
            .unwrap()
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait_for("opener restored", || {
            count() == 1 && active_web(&host).as_ref() == Some(&web)
        });
    };
    fetch_probe(1, "allowed");
    popup_click("/popup-ad");
    wait_for("unfiltered popup reaches server", || {
        count() == 2 && fixture.popup_requests.load(Ordering::SeqCst) == 1
    });
    close_popup();
    publish(true, now);
    let second = FilterCatalog::load(&cache, FilterLanguage::Spanish);
    assert!(second.has_snapshot());
    let second_key = second.content_key();
    assert_ne!(first_key, second_key);
    host.panel.refresh_filters_for_test();
    wait_for("fresh snapshot activated without remote request", || {
        host.panel.installed_content_for_test() == Some(second_key)
    });
    let reloaded = Rc::new(Cell::new(false));
    let handler = web.connect_load_changed({
        let reloaded = reloaded.clone();
        move |_, event| {
            if event == radiance_browser::webkit::LoadEvent::Finished {
                reloaded.set(true);
            }
        }
    });
    web.reload();
    wait_for("local page reloaded", || reloaded.get());
    web.disconnect(handler);
    fetch_probe(2, "blocked");
    // Existing document-start scriptlets neutralize all matching transparent
    // layers and must leave the actual control and allowed handlers working.
    assert_eq!(
        javascript(
            &web,
            r#"(() => {
        window.realClicks=0; window.trapClicks=0; window.delegatedClicks=0;
        const button=document.createElement('button');
        button.id='real-download';
        button.textContent='Download';
        Object.assign(button.style,{position:'fixed',top:'100px',left:'80px',width:'160px',height:'50px',zIndex:10});
        button.addEventListener('click', function legitimateListener(){window.realClicks++;});
        document.body.append(button);
        document.addEventListener('click', function appendChildLegitimate(){window.delegatedClicks++;});
        for(let i=0;i<4;i++){
            const trap=document.createElement('div');
            trap.className='click-trap';
            Object.assign(trap.style,{position:'fixed',inset:'0',background:'transparent',zIndex:100+i});
            if(i%2===0) trap.addEventListener('click',function popTrap(){window.trapClicks++;});
            else trap.onclick=function popTrap(){window.trapClicks++;};
            document.body.append(trap);
        }
        const script=document.createElement('script');
        script.textContent="String.fromCharCode(65); window.adScriptRan = 'atob';";
        document.body.append(script);
        return 'ready';
    })()"#
        ),
        "ready"
    );
    wait_for("all stacked overlays removed from hit testing", || {
        javascript(&web, r#"document.elementFromPoint(160,125)?.id || ''"#) == "real-download"
    });
    assert_eq!(
        javascript(
            &web,
            r#"String([...document.querySelectorAll('.click-trap')].every(e=>getComputedStyle(e).pointerEvents==='none'))"#
        ),
        "true"
    );
    assert_eq!(
        javascript(
            &web,
            "String(window.adScriptRan === 'atob' && String.fromCharCode(65) === 'A')"
        ),
        "true"
    );
    let bounds = web.compute_bounds(&host.window).unwrap();
    for input in [
        BrowserInput::Focus(true),
        BrowserInput::Pointer(Some([bounds.x() + 160., bounds.y() + 125.])),
        BrowserInput::Button {
            button: 1,
            pressed: true,
        },
        BrowserInput::Button {
            button: 1,
            pressed: false,
        },
    ] {
        host.command(HostCommand::Input(input));
    }
    wait_for("first click reaches actual download control", || {
        javascript(&web, "String(window.realClicks)") == "1"
    });
    assert_eq!(javascript(&web, "String(window.trapClicks)"), "0");
    assert_eq!(javascript(&web, "String(window.delegatedClicks)"), "1");
    // The refreshed popup filter must suppress both a direct window and an
    // initially allowed window whose HTTP redirect reaches the blocked URL.
    for target in ["/popup-ad", "/popup-hop"] {
        popup_click(target);
        let started = Instant::now();
        wait_for("popup suppressed and original page preserved", || {
            count() == 1
                && active_web(&host).as_ref() == Some(&web)
                && started.elapsed() >= Duration::from_millis(650)
        });
        assert_eq!(fixture.popup_requests.load(Ordering::SeqCst), 1);
    }
    popup_click("/popup-allowed");
    wait_for("legitimate popup loads", || {
        count() == 2
            && active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.uri().is_some_and(|u| u.ends_with("/popup-allowed"))
            })
    });
    close_popup();
    web.load_uri(&format!("{}popup-ad", fixture.url));
    wait_for("popup-only rule does not block ordinary navigation", || {
        !web.is_loading() && fixture.popup_requests.load(Ordering::SeqCst) == 2
    });
    publish(true, now.saturating_add(1));
    assert_eq!(
        FilterCatalog::load(&cache, FilterLanguage::Spanish).content_key(),
        second_key
    );
    host.retire();
    host.window.destroy();
    drop(web);
    drop(host);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "requires private native GTK display and software rendering"]
fn tab_underline_layout_keeps_selection_and_geometry() {
    if isolated("tab_underline_layout_keeps_selection_and_geometry") {
        return;
    }
    use radiance_browser::{ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode};
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.TabsVisualSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut profiles = ProfileCatalog::default();
    let ids: Vec<_> = [
        ("Blue", ProfileColor::Blue),
        ("Red", ProfileColor::Red),
        ("Green", ProfileColor::Green),
    ]
    .into_iter()
    .map(|(name, color)| {
        profiles
            .upsert(
                None,
                ProfileDraft {
                    name: name.to_string(),
                    mode: ProfileMode::Ephemeral,
                    color,
                },
            )
            .unwrap()
    })
    .collect();
    profiles.set_default(Some(ids[0]));
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles,
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped tabs", || host.window.is_mapped());
    for &id in &ids[1..] {
        config.profiles.set_default(Some(id));
        host.command(HostCommand::Configure(Box::new(config.clone())));
        button(&host, "radiance-browser-add-tab").emit_clicked();
    }
    wait_for("three profile tabs", || {
        named(&host, "radiance-browser-tab").len() == 3
    });
    for (label, title) in named(&host, "radiance-browser-tab-title").into_iter().zip([
        "Startpage",
        "Nueva pestaña",
        "Archivos",
    ]) {
        label.downcast::<gtk::Label>().unwrap().set_text(title);
    }
    let select = |index: usize| {
        named(&host, "radiance-browser-select-tab")[index]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait_for("single selected tab", || {
            let tabs = named(&host, "radiance-browser-tab");
            tabs[index].has_css_class("active-tab")
                && tabs
                    .iter()
                    .filter(|tab| tab.has_css_class("active-tab"))
                    .count()
                    == 1
        });
    };
    let bounds = || {
        named(&host, "radiance-browser-tab")
            .iter()
            .map(|tab| {
                let b = tab.compute_bounds(&host.window).unwrap();
                (b.x(), b.y(), b.width(), b.height())
            })
            .collect::<Vec<_>>()
    };
    select(1);
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let first_bounds = bounds();
    select(0);
    assert_eq!(first_bounds, bounds());
    select(1);
    let capture_active = |name: &str, ink: [u8; 3], index: usize| {
        let (x, y, w, h) = bounds()[index];
        let px = (x + w / 2.) as usize;
        let py = (y + h - 1.) as usize;
        capture_when(&host, name, |frame| {
            if px >= frame.width as usize || py >= frame.height as usize {
                return false;
            }
            let offset = (py * frame.width as usize + px) * 4;
            frame.rgba.get(offset..offset + 3) == Some(ink.as_slice())
        });
    };
    let plus_matches_tab = || {
        let (_, _, _, h) = bounds()[0];
        let add = button(&host, "radiance-browser-add-tab");
        let b = add.compute_bounds(&host.window).unwrap();
        (b.height() - h).abs() <= 1. && (b.width() - h).abs() <= 1.
    };
    wait_for("square new-tab button matching tabs", plus_matches_tab);
    capture_active("tabs-multi-dark", ProfileColor::Red.rgb(), 1);
    config.size = [520, 720];
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: Some((300, true)),
    });
    wait_for("compact tabs", || host.panel.widget().width() == 520);
    assert_browser_insets(&host, "radiance-browser-home-card", 8., 5., false);
    wait_for("compact new-tab button matching tabs", plus_matches_tab);
    capture_active("tabs-compact-dark", ProfileColor::Red.rgb(), 1);
    for i in [2usize, 0usize] {
        named(&host, "radiance-browser-close-tab")[i]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
    }
    wait_for("one remaining active tab", || {
        named(&host, "radiance-browser-tab").len() == 1
    });
    config.colors = *Appearance::Light.colors();
    config.text_scale = 1.5;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: Some((300, true)),
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 12., 7.5, false);
    wait_for("scaled new-tab button matching tabs", plus_matches_tab);
    capture_active("tabs-compact-light-large", ProfileColor::Red.rgb(), 0);
    let renamed = ProfileDraft {
        name: "Red".into(),
        mode: ProfileMode::Ephemeral,
        color: ProfileColor::Purple,
    };
    config.profiles.upsert(Some(ids[1]), renamed).unwrap();
    host.command(HostCommand::Configure(Box::new(config.clone())));
    capture_active("tabs-profile-color-updated", ProfileColor::Purple.rgb(), 0);
    for color in ProfileColor::ALL {
        config
            .profiles
            .upsert(
                Some(ids[1]),
                ProfileDraft {
                    name: "Red".into(),
                    mode: ProfileMode::Ephemeral,
                    color,
                },
            )
            .unwrap();
        host.command(HostCommand::Configure(Box::new(config.clone())));
        capture_active(&format!("tabs-palette-{color:?}"), color.rgb(), 0);
    }
    config.profiles.set_default(None);
    host.command(HostCommand::Configure(Box::new(config.clone())));
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("unprofiled tab", || {
        named(&host, "radiance-browser-tab").len() == 2
    });
    capture_active("tabs-default-accent", config.colors.action, 1);
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display and native input"]
fn tab_context_menu_preserves_active_tab() {
    if isolated("tab_context_menu_preserves_active_tab") {
        return;
    }
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.TabContextSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink, config, compositor);
    host.command(HostCommand::Present);
    wait_for("mapped tabs", || host.window.is_mapped());
    for _ in 0..3 {
        button(&host, "radiance-browser-add-tab").emit_clicked();
    }
    let tabs = || named(&host, "radiance-browser-tab");
    let select = named(&host, "radiance-browser-select-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap();
    select.emit_clicked();
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let active = tabs()[0].clone();
    let target = tabs()[1].clone();
    let settle = || {
        let started = Instant::now();
        wait_for("popup frame settled", || {
            started.elapsed() >= Duration::from_millis(250)
        });
    };
    let open = |tab: &gtk::Widget| {
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused tab shell", || host.window.is_active());
        let bounds = tab.compute_bounds(&host.window).unwrap();
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
        settle();
        for input in [
            BrowserInput::Pointer(Some([
                bounds.x() + bounds.width() / 2.,
                bounds.y() + bounds.height() / 2.,
            ])),
            BrowserInput::Button {
                button: 3,
                pressed: true,
            },
            BrowserInput::Button {
                button: 3,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        wait_for("native tab menu", || {
            named(&host, "radiance-browser-tab-menu")
                .iter()
                .any(WidgetExt::is_mapped)
        });
    };
    open(&target);
    assert!(active.has_css_class("active-tab") && !target.has_css_class("active-tab"));
    settle();
    capture_when(&host, "tabs-context-menu", |frame| {
        // The page above y=160 is intentionally empty except for shell chrome.
        // Visible menu lettering here proves this is not a stale pre-popup frame.
        (60..150).any(|y| {
            (60..400)
                .filter(|&x| {
                    let i = (y * frame.width as usize + x) * 4;
                    frame.rgba[i..i + 3].iter().all(|&v| v > 180)
                })
                .count()
                > 15
        })
    });
    target.activate_action("tab.close-others", None).unwrap();
    wait_for("context target and current tab remain", || {
        tabs().len() == 2
    });
    assert_eq!(tabs(), vec![active.clone(), target.clone()]);
    assert!(active.has_css_class("active-tab"));
    settle();
    open(&target);
    target.activate_action("tab.close", None).unwrap();
    wait_for("single active tab remains", || tabs().len() == 1);
    assert_eq!(tabs(), vec![active.clone()]);
    settle();
    open(&active);
    settle();
    capture(&host, "tabs-context-menu-single");
    active.activate_action("tab.close-others", None).ok();
    assert_eq!(tabs().len(), 1);
    active.activate_action("tab.close", None).unwrap();
    wait_for("last tab closed", || tabs().is_empty());
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display and software rendering"]
fn new_tab_welcome_and_footer_fit_native_panes() {
    if isolated("new_tab_welcome_and_footer_fit_native_panes") {
        return;
    }
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.WelcomeSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped welcome", || host.window.is_mapped());
    wait_for("protection ready before visiting a page", || {
        host.panel.installed_content_for_test().is_some()
    });
    assert!(active_web(&host).is_none() && webkit_children().is_empty());
    for (size, scale, appearance, name) in [
        ([1920, 1080], 1., Appearance::Dark, "welcome-full-dark"),
        ([900, 900], 1., Appearance::Dark, "welcome-split-dark"),
        ([520, 720], 1., Appearance::Dark, "welcome-compact-dark"),
        ([320, 650], 1., Appearance::Dark, "welcome-narrow-dark"),
        (
            [520, 720],
            1.5,
            Appearance::Light,
            "welcome-compact-light-large",
        ),
        ([1920, 1080], 1., Appearance::Dark, "welcome-full-return"),
    ] {
        config.size = size;
        config.expanded = size[0] >= 1920;
        config.text_scale = scale;
        config.colors = *appearance.colors();
        host.command(HostCommand::Configure(Box::new(config.clone())));
        host.command(HostCommand::Viewport {
            size,
            scale: 1.,
            history_search: Some((if size[0] < 600 { 300 } else { 720 }, size[0] < 600)),
        });
        wait_for(name, || {
            if host.panel.widget().width() != size[0] as i32 {
                return false;
            }
            let bounds = |name| {
                named(&host, name)
                    .into_iter()
                    .find(WidgetExt::is_mapped)
                    .and_then(|widget| widget.compute_bounds(&host.window))
            };
            let Some(card) = bounds("radiance-browser-home-card") else {
                return false;
            };
            let Some(mark) = bounds("radiance-browser-home-mark") else {
                return false;
            };
            let Some(heading) = bounds("radiance-browser-home-heading") else {
                return false;
            };
            let Some(search) = bounds("radiance-browser-new-tab-address") else {
                return false;
            };
            let Some(footer) = bounds("radiance-browser-home-footer") else {
                return false;
            };
            mark.y() + mark.height() <= heading.y() + 1.
                && heading.y() + heading.height() <= search.y() + 1.
                && search.y() + search.height() <= footer.y() + 1.
                && footer.y() + footer.height() <= card.y() + card.height() + 1.
                && search.width() > 1.
                && footer.width() > 1.
        });
        let regular = size[0] as f32 / scale >= 640.;
        let horizontal = if regular { 26. } else { 8. } * scale;
        let bottom = if regular { 20. } else { 5. } * scale;
        assert_browser_insets(
            &host,
            "radiance-browser-home-card",
            horizontal,
            bottom,
            false,
        );
        assert!(active_web(&host).is_none() && webkit_children().is_empty());
        let protection = named(&host, "radiance-browser-home-protection")[0]
            .clone()
            .downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(protection.text(), "Protección activa");
        let integrated = named(&host, "radiance-browser-home-integrated")[0]
            .clone()
            .downcast::<gtk::Label>()
            .unwrap();
        assert!(!protection.layout().is_ellipsized() && !integrated.layout().is_ellipsized());
        // Bounds alone may precede the compositor's next frame. Reject
        // stale compact/regular gutters and stale theme pixels.
        let card = named(&host, "radiance-browser-home-card")[0]
            .compute_bounds(&host.window)
            .unwrap();
        let inside = (card.x() + 16.) as usize;
        let outside = (card.x() / 2.) as usize;
        let y = (card.y() + card.height() / 2.) as usize;
        capture_when(&host, name, |frame| {
            let pixel = |x: usize| {
                let offset = (y * frame.width as usize + x) * 4;
                frame.rgba.get(offset..offset + 3)
            };
            pixel(outside) == Some(config.colors.background.as_slice())
                && pixel(inside) == Some(config.colors.panel.as_slice())
        });
    }
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires native GTK and isolated Wayland input"]
fn new_tab_context_selects_profiles_and_manage_settings() {
    if isolated("new_tab_context_selects_profiles_and_manage_settings") {
        return;
    }
    use gtk::gdk::prelude::PopupExt;
    use radiance_browser::{ProfileColor, ProfileDraft, ProfileMode};
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.NewTabProfileSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("profile selector mapped", || host.window.is_mapped());
    assert!(named(&host, "radiance-browser-profiles").is_empty());
    let add = button(&host, "radiance-browser-add-tab");
    let menu = named(&host, "radiance-browser-profile-menu")[0]
        .clone()
        .downcast::<gtk::Popover>()
        .unwrap();
    let tabs = || named(&host, "radiance-browser-tab");
    let settle = || {
        let start = Instant::now();
        wait_for("popup input settled", || {
            start.elapsed() >= Duration::from_millis(250)
        });
    };
    let send_click = |point: [f32; 2], button: u16| {
        for input in [
            BrowserInput::Pointer(Some(point)),
            BrowserInput::Button {
                button,
                pressed: true,
            },
            BrowserInput::Button {
                button,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
    };
    let open = || {
        let count = tabs().len();
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("focused browser pane", || host.window.is_active());
        host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
        settle();
        let b = add.compute_bounds(&host.window).unwrap();
        send_click([b.x() + b.width() / 2., b.y() + b.height() / 2.], 3);
        wait_for("right-click opens profile menu", || menu.is_mapped());
        assert_eq!(tabs().len(), count);
        settle();
    };
    let click_row = |widget: &gtk::Widget| {
        assert!(widget.is_mapped());
        let popup = menu
            .surface()
            .unwrap()
            .downcast::<gtk::gdk::Popup>()
            .unwrap();
        let b = widget.compute_bounds(&menu).unwrap();
        send_click(
            [
                popup.position_x() as f32 + b.x() + b.width() / 2.,
                popup.position_y() as f32 + b.y() + b.height() / 2.,
            ],
            1,
        );
        wait_for("menu closes on selection", || !menu.is_mapped());
        settle();
    };
    let none = || named(&host, "radiance-browser-profile-none")[0].clone();
    let active = || {
        tabs()
            .into_iter()
            .find(|t| t.has_css_class("active-tab"))
            .unwrap()
    };
    let assert_profile_alignment = || {
        let label = |row: &gtk::Widget| row.first_child().unwrap().first_child().unwrap();
        let x = |widget: &gtk::Widget| widget.compute_bounds(&menu).unwrap().x();
        let first = label(&none());
        let first_swatch = first.next_sibling().unwrap();
        let first_mark = first_swatch.next_sibling().unwrap();
        assert!(x(&first) < x(&first_swatch) && x(&first_swatch) < x(&first_mark));
        for row in named(&host, "radiance-browser-profile-choice") {
            let name = label(&row);
            let swatch = name.next_sibling().unwrap();
            let mark = swatch.next_sibling().unwrap();
            assert_eq!(x(&name), x(&first));
            assert_eq!(x(&swatch), x(&first_swatch));
            assert_eq!(x(&mark), x(&first_mark));
        }
        let manage = &named(&host, "radiance-browser-manage-profiles")[0];
        assert_eq!(x(&label(manage)), x(&first));
        assert!(label(manage).next_sibling().is_none());
    };
    open();
    assert_profile_alignment();
    assert!(none().has_css_class("default-profile-choice"));
    assert!(named(&host, "radiance-browser-profile-choice").is_empty());
    capture_when(&host, "plus-profiles-empty", |frame| {
        let accent = config.colors.action;
        let swatch = (60..95)
            .flat_map(|y| (0..frame.width as usize).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let i = (y * frame.width as usize + x) * 4;
                frame.rgba[i..i + 3] == accent
            })
            .count()
            > 20;
        swatch
            && (60..170).any(|y| {
                (50..460)
                    .filter(|&x| {
                        let i = (y * frame.width as usize + x) * 4;
                        frame.rgba[i..i + 3].iter().all(|&v| v > 180)
                    })
                    .count()
                    > 12
            })
    });
    click_row(&none());
    assert_eq!(tabs().len(), 2);
    assert!(!active().has_css_class("profile-accent-blue"));

    let id = config
        .profiles
        .upsert(
            None,
            ProfileDraft {
                name: "Juegos".into(),
                mode: ProfileMode::Persistent,
                color: ProfileColor::Red,
            },
        )
        .unwrap();
    config
        .profiles
        .upsert(
            None,
            ProfileDraft {
                name: "Investigación".into(),
                mode: ProfileMode::Ephemeral,
                color: ProfileColor::Purple,
            },
        )
        .unwrap();
    config.profiles.set_default(Some(id));
    host.configure(config.clone());
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("focus restored after menu dismissal", || {
        host.window.is_active()
    });
    host.command(HostCommand::Input(BrowserInput::Pointer(Some([5., 150.]))));
    settle();
    let b = add.compute_bounds(&host.window).unwrap();
    send_click([b.x() + b.width() / 2., b.y() + b.height() / 2.], 1);
    settle();
    wait_for("left-click opens default profile", || {
        tabs().len() == 3 && active().has_css_class("profile-accent-red")
    });

    open();
    assert_profile_alignment();
    let choices = named(&host, "radiance-browser-profile-choice");
    assert_eq!(choices.len(), 2);
    assert!(choices[0].has_css_class("default-profile-choice"));
    assert!(!none().has_css_class("default-profile-choice"));
    capture_when(&host, "plus-profiles-dark", |frame| {
        // A swatch below the tab strip proves the popup is actually composited.
        let rgb = ProfileColor::Purple.rgb();
        frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, px)| i / frame.width as usize > 60 && px[..3] == rgb)
            .count()
            > 20
    });
    click_row(&choices[1]);
    wait_for("explicit profile selected", || {
        tabs().len() == 4 && active().has_css_class("profile-accent-purple")
    });
    assert_eq!(config.profiles.default_id(), Some(id));

    // Remove extra tabs so the compact shot shows the menu beside a single tab.
    while tabs().len() > 1 {
        button(&host, "radiance-browser-close-tab").emit_clicked();
    }
    config.colors = *Appearance::Light.colors();
    config.text_scale = 1.5;
    host.configure(config.clone());
    host.command(HostCommand::Viewport {
        size: [520, 720],
        scale: 1.,
        history_search: Some((300, true)),
    });
    wait_for("compact new tab menu", || {
        host.panel.widget().width() == 520
    });
    open();
    assert_profile_alignment();
    capture_when(&host, "plus-profiles-compact-light", |frame| {
        let rgb = ProfileColor::Red.rgb();
        let accent = config.colors.action;
        let has_default_swatch = (75..125)
            .flat_map(|y| (230..500).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let i = (y * frame.width as usize + x) * 4;
                frame.rgba[i..i + 3] == accent
            })
            .count()
            > 20;
        has_default_swatch
            && frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(i, px)| i / frame.width as usize > 75 && px[..3] == rgb)
                .count()
                > 20
    });

    let manage = named(&host, "radiance-browser-manage-profiles")[0].clone();
    click_row(&manage);
    assert!(sink.manage_profiles_requested());
    assert_eq!(tabs().len(), 1);
    assert!(
        webkit_children().is_empty(),
        "choosing a blank profile does not start WebKit"
    );
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires native GTK/WebKit and isolated loopback"]
fn address_preview_preserves_full_uri_and_native_editing() {
    if isolated("address_preview_preserves_full_uri_and_native_editing") {
        return;
    }
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.AddressPreviewSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("address smoke mapped", || host.window.is_mapped());
    let fixture = Fixture::new();
    let home = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    home.set_text(&fixture.url);
    home.emit_activate();
    wait_for("local page", || {
        active_web(&host).is_some_and(|web| {
            !web.is_loading() && web.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    let address = named(&host, "radiance-browser-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    let preview = named(&host, "radiance-browser-address-preview")[0]
        .clone()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(address.text().as_str(), fixture.url);
    assert!(preview.label().starts_with("http://"));

    // A real WebKit document with a synthetic HTTPS base URI and no external
    // requests. This exercises URI notifications rather than rewriting chrome.
    let url = "https://www.example.test/sp/search?query=Minecraft";
    web.load_html(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><title>Address preview fixture</title><style>body{background:#edf3f6;color:#182e3e;font:16px system-ui;padding:24px}.marker{position:fixed;bottom:12px;right:12px;width:36px;height:28px;background:#287e3a}</style><h1>Address preview fixture</h1><p>Local test document. No external requests.</p><div class='marker'></div>",
        Some(url),
    );
    wait_for("native HTTPS URI", || {
        !web.is_loading() && web.uri().as_deref() == Some(url) && address.text().as_str() == url
    });

    let click = |widget: &gtk::Widget| {
        let b = widget.compute_bounds(&host.window).unwrap();
        for input in [
            BrowserInput::Focus(true),
            BrowserInput::Pointer(Some([b.x() + b.width() / 2., b.y() + b.height() / 2.])),
            BrowserInput::Button {
                button: 1,
                pressed: true,
            },
            BrowserInput::Button {
                button: 1,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
    };
    let capture_bar = |name: &str, colors: radiance_desktop::theme::Colors, abbreviated: bool| {
        wait_for("native address display state", || {
            preview.is_mapped() == abbreviated
        });
        let expected = if abbreviated {
            colors.rule
        } else {
            colors.action
        };
        capture_when(&host, name, |frame| {
            let Some(b) = address.compute_bounds(&host.window) else {
                return false;
            };
            let left = b.x() as usize;
            let top = b.y() as usize;
            let right = (b.x() + b.width()) as usize;
            let bottom = (b.y() + b.height()) as usize;
            if right >= frame.width as usize
                || bottom >= frame.height as usize
                || right <= left + 20
                || bottom <= top + 4
            {
                return false;
            }
            let pixel = |x: usize, y: usize| {
                &frame.rgba
                    [(y * frame.width as usize + x) * 4..(y * frame.width as usize + x) * 4 + 3]
            };
            let ink = |color: [u8; 3]| {
                (top + 3..bottom - 3)
                    .flat_map(|y| (left + 3..right - 3).map(move |x| (x, y)))
                    .filter(|&(x, y)| pixel(x, y) == color.as_slice())
                    .count()
            };
            // Verify both text colors are present in the idle field and the
            // focused field has a focus border and full-strength text.
            let border = (top.saturating_sub(1)..top + 3).any(|y| {
                (left + 5..right - 5)
                    .filter(|&x| {
                        pixel(x, y)
                            .iter()
                            .zip(expected)
                            .map(|(&a, b)| a.abs_diff(b) as u16)
                            .sum::<u16>()
                            < 18
                    })
                    .count()
                    > 30
            });
            // Match the lower-right marker of the loaded document, not an old
            // frame whose WebKit buffer still has the previous dimensions.
            let Some(web_bounds) = web.compute_bounds(&host.window) else {
                return false;
            };
            let marker_x = (web_bounds.x() + web_bounds.width() - 30.) as usize;
            let marker_y = (web_bounds.y() + web_bounds.height() - 22.) as usize;
            if marker_x >= frame.width as usize
                || marker_y >= frame.height as usize
                || pixel(marker_x, marker_y) != [40, 126, 58]
            {
                return false;
            }
            ink(colors.text) > 8
                && if abbreviated {
                    ink(colors.muted) > 8
                } else {
                    border
                }
        });
    };

    click(web.upcast_ref());
    wait_for("formatted idle URL", || {
        preview.is_mapped() && preview.label().as_str() == "example.test/sp/search?query=Minecraft"
    });
    assert_eq!(address.text().as_str(), url);
    capture_bar("address-idle-dark", config.colors, true);

    click(address.upcast_ref());
    wait_for("click reveals canonical URL", || !preview.is_mapped());
    assert_eq!(address.text().as_str(), url);
    address.select_region(0, 0);
    capture_bar("address-focused-dark", config.colors, false);
    // A transient focus change must not destroy an in-progress edit.
    address.set_text("edited draft");
    click(web.upcast_ref());
    wait_for("draft retained on blur", || {
        !address.has_css_class("address-preview-active")
            && address.text().as_str() == "edited draft"
            && web.has_focus()
    });
    click(address.upcast_ref());
    wait_for("draft available to continue editing", || {
        !preview.is_mapped()
    });
    address.set_text(url);
    click(web.upcast_ref());
    wait_for("loaded URI regains preview", || preview.is_mapped());

    config.colors = *Appearance::Light.colors();
    config.text_scale = 1.5;
    host.configure(config.clone());
    host.command(HostCommand::Viewport {
        size: [520, 720],
        scale: 1.,
        history_search: Some((300, true)),
    });
    wait_for("compact address", || host.panel.widget().width() == 520);
    click(web.upcast_ref());
    capture_bar("address-idle-light-large", config.colors, true);
    click(address.upcast_ref());
    wait_for("compact focused address", || !preview.is_mapped());
    assert_eq!(address.text().as_str(), url);
    address.select_region(0, 0);
    capture_bar("address-focused-light-large", config.colors, false);

    // Submitting the complete canonical URL goes through the existing native
    // entry activation and navigation logic. Block external network access.
    let requested = Rc::new(RefCell::new(None::<String>));
    let handler = web.connect_decide_policy({
        let requested = requested.clone();
        move |_, decision, _| {
            if let Some(uri) = decision
                .downcast_ref::<radiance_browser::webkit::NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|a| a.request())
                .and_then(|r| r.uri())
            {
                requested.replace(Some(uri.to_string()));
                decision.ignore();
                return true;
            }
            false
        }
    });
    address.emit_activate();
    wait_for("full URL submitted", || requested.borrow().is_some());
    assert_eq!(requested.borrow().as_deref(), Some(url));
    web.disconnect(handler);
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires built browser helper, software rendering, WebKit and loopback"]
fn offscreen_panel_frames_input_and_native_sessions() {
    if isolated("offscreen_panel_frames_input_and_native_sessions") {
        return;
    }
    let (sink, _failed) = EventSink::new();
    let compositor = private_compositor(&sink, [1110, 720]).unwrap();
    gtk::init().expect("GTK native initialization");
    assert!(
        gtk::gdk::Display::default()
            .unwrap()
            .type_()
            .name()
            .contains("Wayland")
    );
    let application = gtk::Application::new(
        Some("org.radiance.HostSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application
        .register(None::<&gio::Cancellable>)
        .expect("register isolated application");
    let mut cfg = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *radiance_desktop::theme::Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: Some(600),
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1110, 720],
    };
    let host = Host::new(&application, sink.clone(), cfg.clone(), compositor);
    let initial = gtk::Window::list_toplevels();
    assert!(!host.window.is_visible());
    host.ready();
    assert!(matches!(sink.next(), Some(HostEvent::Ready)));
    host.command(HostCommand::Present);
    wait_for("map and allocate panes", || {
        host.window.is_mapped() && host.window.width() > 800 && host.panel.widget().width() > 0
    });
    assert_eq!(initial.len(), 1);
    let fixture = Fixture::new();
    wait_for("protection preloaded without launching a page", || {
        host.panel.installed_content_for_test().is_some()
    });
    assert!(
        webkit_children().is_empty(),
        "blank tab starts no WebKit subprocesses even after filter preloading"
    );
    let entry = named(&host, "radiance-browser-new-tab-address")
        .pop()
        .unwrap()
        .downcast::<gtk::Entry>()
        .unwrap();
    host.command(HostCommand::Viewport {
        size: cfg.size,
        scale: 1.,
        history_search: Some((300, false)),
    });
    wait_for("map matching history search size", || {
        host.panel.history_search_width() == 300 && entry.width() > 0
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    host.command(HostCommand::Viewport {
        size: [520, 720],
        scale: 1.,
        history_search: Some((300, true)),
    });
    wait_for("compact home", || host.panel.widget().width() == 520);
    assert_browser_insets(&host, "radiance-browser-home-card", 8., 5., false);
    capture(&host, "compact-home");
    host.command(HostCommand::Viewport {
        size: cfg.size,
        scale: 1.,
        history_search: Some((300, false)),
    });
    wait_for("regular home", || {
        host.panel.widget().width() == cfg.size[0] as i32
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let bounds = entry.compute_bounds(&host.window).unwrap();
    let point = [
        bounds.x() + bounds.width() / 2.,
        bounds.y() + bounds.height() / 2.,
    ];
    for input in [
        BrowserInput::Focus(true),
        BrowserInput::Pointer(Some(point)),
        BrowserInput::Button {
            button: 1,
            pressed: true,
        },
        BrowserInput::Button {
            button: 1,
            pressed: false,
        },
    ] {
        host.command(HostCommand::Input(input));
    }
    wait_for("address entry enables text-input-v3", || {
        sink.ime_generation().is_some()
    });
    let generation = sink.ime_generation().unwrap();
    let ime = |generation, input| {
        host.command(HostCommand::Input(BrowserInput::Ime { generation, input }))
    };
    ime(
        generation.wrapping_add(1),
        bridge::ImeInput::Commit("wrong field".into()),
    );
    ime(
        generation,
        bridge::ImeInput::Preedit("東京".into(), Some((0, "東京".len()))),
    );
    ime(generation, bridge::ImeInput::Commit("東京🌙".into()));
    wait_for("active IME commits multibyte text only once", || {
        entry.text() == "東京🌙"
    });
    entry.set_text("");
    assert!(named(&host, "radiance-browser-profiles").is_empty());
    capture(&host, "new-tab");
    let close = button(&host, "radiance-browser-close-tab")
        .compute_bounds(&host.window)
        .unwrap();
    verify_wire(
        &cfg,
        [
            close.x() + close.width() / 2.,
            close.y() + close.height() / 2.,
        ],
    );
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("protected local page", || {
        active_web(&host).is_some_and(|w| {
            !w.is_loading() && w.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    assert!(!webkit_children().is_empty());
    assert_private_native(&host, &web);
    assert!(web.network_session().unwrap().is_ephemeral());
    assert_browser_insets(&host, "radiance-browser-webview", 26., 20., true);
    host.command(HostCommand::Viewport {
        size: [520, 720],
        scale: 1.,
        history_search: Some((300, true)),
    });
    wait_for("compact loaded page", || host.panel.widget().width() == 520);
    assert_browser_insets(&host, "radiance-browser-webview", 8., 5., true);
    capture(&host, "compact-web");
    host.command(HostCommand::Viewport {
        size: cfg.size,
        scale: 1.,
        history_search: Some((300, false)),
    });
    wait_for("regular loaded page", || {
        host.panel.widget().width() == cfg.size[0] as i32
    });
    assert_browser_insets(&host, "radiance-browser-webview", 26., 20., true);
    capture(&host, "split");
    // Test every published frame while the actual hosted WebView grows and shrinks.
    let _ = host.sink.take_frame_audit();
    let expanded_size = [1450, cfg.size[1]];
    cfg.expanded = true;
    host.configure(cfg.clone());
    host.command(HostCommand::Viewport {
        size: expanded_size,
        scale: 1.,
        history_search: None,
    });
    wait_for("expanded", || {
        host.panel.widget().width() == expanded_size[0] as i32 && web.width() > 900
    });
    assert_browser_insets(&host, "radiance-browser-webview", 26., 20., true);
    assert_private_native(&host, &web);
    capture(&host, "expanded");
    cfg.expanded = false;
    host.configure(cfg.clone());
    host.command(HostCommand::Viewport {
        size: cfg.size,
        scale: 1.,
        history_search: Some((300, false)),
    });
    wait_for("restored split", || {
        host.panel.widget().width() == cfg.size[0] as i32
    });
    capture(&host, "split");
    let frames = host.sink.take_frame_audit();
    assert!(frames.iter().any(|(size, _)| *size == expanded_size));
    assert!(frames.iter().any(|(size, _)| *size == cfg.size));
    assert!(
        frames
            .iter()
            .all(|(size, opaque)| (*size == cfg.size || *size == expanded_size) && *opaque),
        "invalid resize frame: {frames:?}"
    );
    // Modal blocking never unmaps the layout, changes CSS size classes, or
    // triggers a new viewport. Repeat and inspect geometry through each state.
    let geometry = web.compute_bounds(&host.window).unwrap();
    let root = host.panel.widget();
    let classes = root.css_classes();
    let stable = || {
        let context = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_millis(90);
        while Instant::now() < deadline {
            for _ in 0..32 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            assert!(root.is_mapped());
            assert_eq!(root.css_classes(), classes);
            assert_eq!(web.compute_bounds(&host.window), Some(geometry));
            thread::sleep(Duration::from_millis(5));
        }
    };
    for _ in 0..5 {
        cfg.blocked = true;
        host.configure(cfg.clone());
        stable();
        cfg.blocked = false;
        host.configure(cfg.clone());
        stable();
        assert_eq!(active_web(&host).as_ref(), Some(&web));
    }
    let resumed_frames = host.sink.take_frame_audit();
    assert!(!resumed_frames.is_empty());
    assert!(
        resumed_frames
            .iter()
            .all(|(size, opaque)| *size == cfg.size && *opaque)
    );
    // Intercept an actual submitted toolbar query before any external request.
    let captured = Rc::new(RefCell::new(None::<String>));
    let handler = web.connect_decide_policy({
        let captured = captured.clone();
        move |_, decision, _| {
            if let Some(uri) = decision
                .downcast_ref::<radiance_browser::webkit::NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|a| a.request())
                .and_then(|r| r.uri())
                // Capture before any external network access, including an
                // incorrect provider URL produced by a regression.
                && (uri.starts_with("https://") || uri.starts_with("http://"))
            {
                captured.replace(Some(uri.to_string()));
                decision.ignore();
                return true;
            }
            false
        }
    });
    let toolbar = named(&host, "radiance-browser-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    for engine in radiance_browser::SearchEngine::ALL {
        let filter_token = host.panel.filter_cancel_for_test();
        cfg.search_engine = engine;
        host.configure(cfg.clone());
        assert_eq!(active_web(&host).as_ref(), Some(&web));
        assert!(Arc::ptr_eq(
            &filter_token,
            &host.panel.filter_cancel_for_test()
        ));
        assert!(!filter_token.load(Ordering::Relaxed));
        captured.take();
        toolbar.set_text("amatista & cristal");
        toolbar.emit_activate();
        wait_for(
            "selected provider query from the real address entry",
            || captured.borrow().is_some(),
        );
        assert_eq!(
            captured.borrow().as_deref(),
            Some(engine.search_url("amatista & cristal").as_str())
        );
    }
    cfg.search_engine = Default::default();
    host.configure(cfg.clone());
    web.disconnect(handler);
    cfg.visible = false;
    host.configure(cfg.clone());
    cfg.visible = true;
    host.configure(cfg.clone());
    wait_for("hidden session restore", || {
        active_web(&host).as_ref() == Some(&web)
    });
    assert_eq!(
        javascript(&web, "document.title"),
        "Radiance Wayland fixture"
    );
    let session = web.network_session().unwrap();
    let weak = web.downgrade();
    drop(web);
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("active blank tab", || active_web(&host).is_none());
    assert_eq!(
        host.panel.sweep_memory_for_test(Duration::from_secs(1800)),
        1
    );
    wait_for("release idle WebView", || weak.upgrade().is_none());
    let first = named(&host, "radiance-browser-tab")
        .into_iter()
        .next()
        .unwrap();
    first
        .first_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait_for("restore suspended page", || {
        active_web(&host).is_some_and(|w| {
            !w.is_loading() && w.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    assert_eq!(
        active_web(&host).unwrap().network_session().as_ref(),
        Some(&session)
    );
    drop(session);
    assert_eq!(
        host.panel.sweep_memory_for_test(Duration::from_secs(1800)),
        0
    );
    // An offered GET is cancelled in WebKit before the parent sees it.
    let web = active_web(&host).unwrap();
    let landing = web.uri().unwrap().to_string();
    let native = Rc::new(RefCell::new(None));
    let session = web.network_session().unwrap();
    session.connect_download_started({
        let native = native.clone();
        move |_, download| {
            native.replace(Some(download.clone()));
        }
    });
    javascript(&web, "document.getElementById('handoff').click(); 'sent'");
    drop(session);
    drop(web);
    let mut offered = None;
    wait_for("browser transfers the download request", || {
        offered = sink.offered_download();
        offered.is_some()
    });
    let offer = offered.unwrap();
    assert_eq!(offer.suggested, "fixture.bin");
    assert_eq!(offer.url, fixture.file_url);
    let origin = offer.origin.clone().expect("real landing page captured");
    assert_eq!(origin.page, landing);
    assert_eq!(origin.suggested, offer.suggested);
    assert!(
        offer
            .cookie
            .as_deref()
            .is_some_and(|c| c.contains("radiance_fixture=authenticated"))
    );
    assert_eq!(offer.referer.as_deref(), Some(fixture.url.as_str()));
    let download = native.take().unwrap();
    assert!(download.destination().is_none());
    wait_for("native transfer cancelled", || {
        !radiance_browser::Browser::has_active_downloads()
    });
    let previous_view = active_web(&host).unwrap();
    host.command(HostCommand::OpenReplacement(origin));
    wait_for("replacement reuses the live original tab", || {
        active_web(&host).as_ref() == Some(&previous_view)
            && named(&host, "radiance-browser-tab-title").len() == 2
    });
    drop(previous_view);
    for _ in 0..2 {
        button(&host, "radiance-browser-close-tab").emit_clicked();
    }
    host.command(HostCommand::Retire);
    drop(download);
    wait_for(
        "retired helper exits independently of the Radiance download",
        || sink.drained(),
    );
    wait_for("last tab releases WebKit", || webkit_children().is_empty());
    // The Radiance HTTP engine owns the bytes, even after the browser shuts down.
    let tmp = glib::mkdtemp(std::env::temp_dir().join("radiance-handoff-XXXXXX")).unwrap();
    let selected = tmp.join("selected.bin");
    let destination =
        radiance_desktop::resolve_destination(&offer.url, selected.to_str().unwrap()).unwrap();
    let options = radiance_desktop::TransferOptions {
        browser_context: offer.context(),
        ..Default::default()
    };
    let (_, result) = radiance_desktop::transfer::download_with_options(
        &offer.url,
        destination,
        None,
        &AtomicBool::new(false),
        &options,
        |_| {},
    );
    assert_eq!(result.unwrap(), 5);
    assert_eq!(std::fs::read(&selected).unwrap(), b"hello");
    std::fs::remove_file(selected).unwrap();
    std::fs::remove_dir(tmp).unwrap();
    sink.finish();
    let mut closed = Vec::new();
    while let Some(event) = sink.next() {
        match event {
            HostEvent::LastTabClosed => closed.push("last"),
            HostEvent::Retired => closed.push("retired"),
            HostEvent::Drained => closed.push("drained"),
            _ => {}
        }
    }
    assert_eq!(closed, ["last", "retired", "drained"]);
    assert!(!host.window.is_visible());
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display"]
fn persistent_profile_reopens_after_cancelled_handoff_and_notices_keep_geometry() {
    let Some((root, store, profiles, id)) = profile_release::parallel_fixture() else {
        return;
    };
    use radiance_desktop::{i18n::Language, theme::Appearance};
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.ProfileRetrySmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: Some(ipc::path_bytes(&root)),
        catalog_available: true,
        profiles,
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1000, 700],
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("profile protection prepared", || {
        host.panel.installed_content_for_test().is_some()
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 26., 20., false);
    let fixture = Fixture::new();
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    let status = named(&host, "radiance-browser-status")[0]
        .clone()
        .downcast::<gtk::Label>()
        .unwrap();
    let geometry = |name: &str| {
        named(&host, name)
            .into_iter()
            .find(WidgetExt::is_mapped)
            .unwrap()
            .compute_bounds(&host.window)
            .unwrap()
    };
    let original = geometry("radiance-browser-home-card");
    let original_entry = geometry("radiance-browser-new-tab-address");
    let previous_owner = store.session(Some(id)).unwrap();
    let radiance_browser::SessionProfile::Persistent(lease) = &previous_owner else {
        panic!("persistent fixture must open an encrypted lease");
    };
    std::fs::write(lease.data.join("parallel-fixture"), b"retained").unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("temporarily contended profile", || {
        status.is_mapped() && status.text().contains("se libere el perfil")
    });
    assert!(active_web(&host).is_none());
    assert_eq!(geometry("radiance-browser-home-card"), original);
    assert_eq!(geometry("radiance-browser-new-tab-address"), original_entry);
    let status_frame = |frame: &BrowserFrame, colors: radiance_desktop::theme::Colors| {
        let Some(b) = status.compute_bounds(&host.window) else {
            return false;
        };
        if b.width() < 40. || b.height() < 12. {
            return false;
        }
        let y = (b.y() + b.height() / 2.) as usize;
        let pixel = |x: usize| {
            let offset = (y * frame.width as usize + x) * 4;
            frame.rgba.get(offset..offset + 3)
        };
        pixel(b.x() as usize + 1) == Some(colors.bar.as_slice())
            && pixel((b.x() + b.width() - 4.) as usize) == Some(colors.panel.as_slice())
    };
    capture_when(&host, "profile-waiting-stable-home", |f| {
        status_frame(f, config.colors)
    });
    drop(previous_owner);
    wait_for(
        "profile opens automatically after releasing the lease",
        || {
            active_web(&host).is_some_and(|w| {
                !w.is_loading() && w.title().as_deref() == Some("Radiance Wayland fixture")
            })
        },
    );
    assert!(!status.is_visible());
    let web = active_web(&host).unwrap();
    assert!(!web.network_session().unwrap().is_ephemeral());
    javascript(&web, "document.getElementById('handoff').click(); 'sent'");
    drop(web);
    wait_for("handed off and cancelled native transfer", || {
        sink.offered_download().is_some() && !radiance_browser::Browser::has_active_downloads()
    });
    let web = active_web(&host).unwrap();
    javascript(&web, "document.getElementById('handoff').click(); 'sent'");
    drop(web);
    wait_for(
        "second offer from the same profile without a native transfer",
        || sink.offered_download_count() == 2 && !radiance_browser::Browser::has_active_downloads(),
    );
    // The native transfer is cancelled independently of whether Radiance keeps
    // or removes the HTTP downloads. Close its tab and immediately navigate.
    button(&host, "radiance-browser-add-tab").emit_clicked();
    wait_for("new blank tab", || active_web(&host).is_none());
    named(&host, "radiance-browser-close-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    config.size = [520, 700];
    config.text_scale = 1.5;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    assert_browser_insets(&host, "radiance-browser-home-card", 12., 7.5, false);
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&format!("{}tab-icon-page-none", fixture.url));
    entry.emit_activate();
    wait_for(
        "same profile can navigate after closing transfer tab",
        || {
            active_web(&host)
                .is_some_and(|w| !w.is_loading() && w.title().as_deref() == Some("Example"))
        },
    );
    assert_browser_insets(&host, "radiance-browser-webview", 12., 7.5, true);
    let web_bounds = geometry("radiance-browser-webview");
    let toolbar_bounds = geometry("radiance-browser-toolbar");
    let fresh_page = |f: &BrowserFrame| {
        let x = (web_bounds.x() + web_bounds.width() - 16.) as usize;
        let y = (web_bounds.y() + web_bounds.height() / 2.) as usize;
        let offset = (y * f.width as usize + x) * 4;
        f.rgba.get(offset..offset + 3) == Some(&[255, 255, 255])
    };
    // Wait for the real simple fixture's white page at its compact allocation.
    capture_when(&host, "compact-page-settled", fresh_page);
    let address = named(&host, "radiance-browser-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    address.set_text("file:///not-allowed");
    address.emit_activate();
    wait_for("temporary notice displayed", || status.is_mapped());
    assert_eq!(geometry("radiance-browser-webview"), web_bounds);
    assert_eq!(geometry("radiance-browser-toolbar"), toolbar_bounds);
    let stable_until = Instant::now() + Duration::from_millis(400);
    wait_for("toast redraw", || Instant::now() >= stable_until);
    capture(&host, "status-compact-web-diagnostic");
    capture_when(&host, "status-compact-web", |f| {
        fresh_page(f) && status_frame(f, config.colors)
    });
    wait_for("temporary notice disappears", || !status.is_visible());
    assert_eq!(geometry("radiance-browser-webview"), web_bounds);
    assert_eq!(geometry("radiance-browser-toolbar"), toolbar_bounds);
    profile_release::exercise_parallel(&host, &fixture);
    profile_release::finish_parallel_retirement(&host, &sink, &root);
}

#[test]
#[ignore = "requires a private GTK display"]
fn tab_icons_and_loading_keep_native_geometry() {
    if isolated("tab_icons_and_loading_keep_native_geometry") {
        return;
    }
    use radiance_desktop::theme::Appearance;
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.TabIconSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1000, 700],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("mapped shell", || {
        host.window.is_mapped() && host.window.is_active()
    });
    let fixture = Fixture::new();
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    let slot = named(&host, "radiance-browser-tab-icon")[0].clone();
    let picture = named(&host, "radiance-browser-tab-favicon")[0]
        .clone()
        .downcast::<gtk::Picture>()
        .unwrap();
    let spinner = named(&host, "radiance-browser-tab-spinner")[0]
        .clone()
        .downcast::<gtk::Spinner>()
        .unwrap();
    let select = button(&host, "radiance-browser-select-tab");
    wait_for("blank icon allocated", || slot.width() == 16);
    capture(&host, "tab-icon-blank-dark");
    entry.set_text(&format!("{}tab-icon-page-red", fixture.url));
    entry.emit_activate();
    wait_for("actual native load spinner", || spinner.is_mapped());
    assert!(!picture.is_visible());
    assert!(select.grab_focus());
    host.window.set_focus_visible(true);
    capture_when(&host, "tab-icon-loading-dark", |frame| {
        if !spinner.is_mapped() {
            return false;
        }
        let Some(b) = select.compute_bounds(&host.window) else {
            return false;
        };
        let Some(icon) = slot.compute_bounds(&host.window) else {
            return false;
        };
        let pixel = |x: usize, y: usize| {
            let offset = (y * frame.width as usize + x) * 4;
            frame.rgba.get(offset..offset + 3)
        };
        let cx = (icon.x() + icon.width() / 2.) as usize;
        let cy = (icon.y() + icon.height() / 2.) as usize;
        let panel = config.colors.panel.as_slice();
        let ring = (cx - 7..=cx + 7).any(|x| {
            (cy - 7..=cy + 7).any(|y| {
                pixel(x, y)
                    .is_some_and(|rgb| rgb.iter().zip(panel).any(|(a, b)| a.abs_diff(*b) > 55))
            })
        });
        // A real spinner has a clear center and painted ring. A stale frame
        // with the fallback globe has a painted horizontal center stroke.
        ring && pixel(cx, cy) == Some(panel)
            && pixel((b.x() + b.width() / 2.) as usize, b.y() as usize) == Some(panel)
    });
    wait_for("website favicon received", || {
        picture.is_mapped() && !spinner.is_visible()
    });
    assert!(picture.paintable().is_some());
    assert_eq!(slot.width(), 16);
    let icon_pixels = |index: usize, rgb: [u8; 3], frame: &BrowserFrame| {
        let icons = named(&host, "radiance-browser-tab-icon");
        let Some(b) = icons[index].compute_bounds(&host.window) else {
            return false;
        };
        let x = (b.x() + b.width() / 2.) as usize;
        let y = (b.y() + b.height() / 2.) as usize;
        let offset = (y * frame.width as usize + x) * 4;
        frame.rgba.get(offset..offset + 3) == Some(rgb.as_slice())
    };
    capture_when(&host, "tab-favicon-dark", |f| {
        icon_pixels(0, [215, 38, 52], f)
    });
    button(&host, "radiance-browser-add-tab").emit_clicked();
    let entry = named(&host, "radiance-browser-new-tab-address")[1]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&format!("{}tab-icon-page-green", fixture.url));
    entry.emit_activate();
    wait_for("second favicon received", || {
        named(&host, "radiance-browser-tab-favicon")[1].is_mapped()
    });
    config.size = [520, 700];
    config.colors = *Appearance::Light.colors();
    config.text_scale = 1.5;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    host.command(HostCommand::Viewport {
        size: config.size,
        scale: 1.,
        history_search: None,
    });
    wait_for("compact scaled icons", || {
        host.window.width() == 520 && slot.width() == 24
    });
    let page_fills_card = |frame: &BrowserFrame| {
        let Some(web) = active_web(&host) else {
            return false;
        };
        let Some(bounds) = web.compute_bounds(&host.window) else {
            return false;
        };
        let x = bounds.x() + bounds.width() - 12.;
        let y = bounds.y() + bounds.height() - 12.;
        let offset = (y as usize * frame.width as usize + x as usize) * 4;
        frame.rgba.get(offset..offset + 3) == Some(&[255, 255, 255])
    };
    capture_when(&host, "tab-favicon-compact-light", |f| {
        icon_pixels(0, [215, 38, 52], f) && icon_pixels(1, [34, 181, 91], f) && page_fills_card(f)
    });
    let web = active_web(&host).unwrap();
    web.load_uri(&format!("{}tab-icon-page-none", fixture.url));
    wait_for("page without favicon", || {
        !web.is_loading()
            && web
                .uri()
                .is_some_and(|uri| uri.ends_with("/tab-icon-page-none"))
            && !named(&host, "radiance-browser-tab-favicon")[1].is_visible()
            && !named(&host, "radiance-browser-tab-spinner")[1].is_visible()
    });
    capture_when(&host, "tab-favicon-fallback-light", |f| {
        icon_pixels(0, [215, 38, 52], f)
            && icon_pixels(1, config.colors.text, f)
            && page_fills_card(f)
    });
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display"]
fn tab_titles_follow_radiance_palette_when_unfocused() {
    if isolated("tab_titles_follow_radiance_palette_when_unfocused") {
        return;
    }
    use radiance_desktop::theme::Appearance;

    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.TabContrastSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Light.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1000, 700],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped native shell", || host.window.is_mapped());
    named(&host, "radiance-browser-add-tab")[0]
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait_for("two tabs", || {
        named(&host, "radiance-browser-tab-title").len() == 2
    });
    let titles = named(&host, "radiance-browser-tab-title");
    let status = named(&host, "radiance-browser-status")[0]
        .clone()
        .downcast::<gtk::Label>()
        .unwrap();
    status.set_label("Preparando la protección del navegador…");
    status.set_visible(true);
    let actual_rgb = |title: &gtk::Widget| {
        let color = title.color();
        [color.red(), color.green(), color.blue()].map(|ch| (ch * 255.).round() as u8)
    };
    for appearance in [Appearance::Light, Appearance::Dark] {
        config.colors = *appearance.colors();
        host.command(HostCommand::Configure(Box::new(config.clone())));
        for focused in [true, false] {
            host.command(HostCommand::Input(BrowserInput::Focus(focused)));
            wait_for("tab palette and focus", || {
                host.window.is_active() == focused
                    && titles.iter().all(|title| {
                        title.state_flags().contains(gtk::StateFlags::BACKDROP) != focused
                    })
                    && actual_rgb(&titles[0]) == config.colors.muted
                    && actual_rgb(&titles[1]) == config.colors.text
            });
            assert_eq!(actual_rgb(&titles[0]), config.colors.muted);
            assert_eq!(actual_rgb(&titles[1]), config.colors.text);
            host.panel.widget().queue_draw();
            wait_for("status background matches card", || {
                let Some(bounds) = status.compute_bounds(&host.window) else {
                    return false;
                };
                if bounds.width() < 100. || bounds.height() < 8. {
                    return false;
                }
                let Some(frame) = host.sink.take_frame() else {
                    return false;
                };
                let x = (bounds.x() + bounds.width() - 8.) as usize;
                let y = (bounds.y() + bounds.height() / 2.) as usize;
                if x >= frame.width as usize || y >= frame.height as usize {
                    return false;
                }
                let offset = (y * frame.width as usize + x) * 4;
                frame
                    .rgba
                    .get(offset..offset + 3)
                    .is_some_and(|pixel| pixel == config.colors.panel)
            });
        }
    }
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display and emoji font"]
fn native_emoji_picker_uses_radiance_palette_and_inserts_text() {
    if isolated("native_emoji_picker_uses_radiance_palette_and_inserts_text") {
        return;
    }
    use radiance_desktop::theme::Appearance;

    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [900, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.EmojiSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [900, 700],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped native shell", || host.window.is_mapped());
    host.command(HostCommand::Input(BrowserInput::Focus(true)));
    wait_for("activated shell", || host.window.is_active());
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    let text = entry.delegate().unwrap().downcast::<gtk::Text>().unwrap();
    for (appearance, label, scale) in [
        (Appearance::Dark, "emoji-dark", 1.),
        (Appearance::Light, "emoji-light", 1.),
        (Appearance::Light, "emoji-light-enlarged", 1.25),
    ] {
        config.colors = *appearance.colors();
        config.text_scale = scale;
        host.command(HostCommand::Configure(Box::new(config.clone())));
        entry.set_text("");
        assert!(entry.grab_focus());
        text.activate_action("misc.insert-emoji", None).unwrap();
        let widgets = || {
            let mut widgets = Vec::new();
            descendants(host.panel.widget().upcast_ref(), &mut widgets);
            widgets
        };
        wait_for("mapped emoji chooser and emoji cells", || {
            widgets()
                .iter()
                .any(|w| w.has_css_class("emoji-picker") && w.is_mapped())
                && widgets()
                    .iter()
                    .any(|w| w.css_name() == "emoji" && w.is_mapped())
        });
        let chooser = widgets()
            .into_iter()
            .find(|w| w.has_css_class("emoji-picker") && w.is_mapped())
            .unwrap();
        let mut child_widgets = Vec::new();
        descendants(&chooser, &mut child_widgets);
        let header = child_widgets
            .iter()
            .find(|w| {
                w.css_name() == "label"
                    && w.is_mapped()
                    && w.parent().is_some_and(|parent| parent.css_name() == "box")
                    && w.downcast_ref::<gtk::Label>()
                        .is_some_and(|label| !label.text().is_empty())
            })
            .unwrap();
        let color = header.color();
        assert_eq!(
            [color.red(), color.green(), color.blue()].map(|ch| (ch * 255.).round() as u8),
            config.colors.text
        );
        let search = child_widgets
            .iter()
            .find_map(|w| w.clone().downcast::<gtk::SearchEntry>().ok())
            .unwrap();
        let all_cells = child_widgets
            .iter()
            .filter(|w| w.css_name() == "emoji" && w.is_mapped())
            .count();
        capture(&host, label);
        search.set_text("grinning");
        let visible_cells = || {
            let mut descendants_of_chooser = Vec::new();
            descendants(&chooser, &mut descendants_of_chooser);
            descendants_of_chooser
                .into_iter()
                .filter(|w| w.css_name() == "emoji" && w.is_mapped())
                .collect::<Vec<_>>()
        };
        wait_for("filtered emoji results", || {
            let results = visible_cells();
            !results.is_empty() && results.len() < all_cells
        });
        // Activate a real filtered GTK flow box child, not a synthetic insertion.
        let result = visible_cells()[0]
            .clone()
            .downcast::<gtk::FlowBoxChild>()
            .unwrap();
        result.emit_activate();
        wait_for("emoji inserted into address field", || {
            !entry.text().is_empty()
        });
        assert!(entry.text().chars().any(|ch| ch as u32 >= 0x1f000));
        wait_for("dismissed picker", || !chooser.is_mapped());
    }
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display"]
fn full_view_scrollbars_keep_positive_geometry() {
    if isolated("full_view_scrollbars_keep_positive_geometry") {
        return;
    }
    use radiance_desktop::theme::Appearance;
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [420, 650]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.ScrollbarSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Dark.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [420, 650],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped browser", || host.window.is_mapped());
    for _ in 0..9 {
        button(&host, "radiance-browser-add-tab").emit_clicked();
    }
    wait_for("ten scrollable tabs", || {
        named(&host, "radiance-browser-tab-title").len() == 10
    });
    let mut widgets = Vec::new();
    descendants(host.panel.widget().upcast_ref(), &mut widgets);
    let scroller = widgets
        .into_iter()
        .find(|w| w.has_css_class("browser-tab-scroll"))
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    wait_for("visible compact tab scrollbar", || {
        scroller.hscrollbar().is_mapped()
    });
    for cycle in 0..12 {
        let full = cycle % 2 == 0;
        let size = [if full { 1200 } else { 420 }, 650];
        config.expanded = full;
        config.size = size;
        config.text_scale = if cycle % 4 < 2 { 1. } else { 1.5 };
        config.colors = *if full {
            Appearance::Light
        } else {
            Appearance::Dark
        }
        .colors();
        host.command(HostCommand::Configure(Box::new(config.clone())));
        host.command(HostCommand::Viewport {
            size,
            scale: 1.,
            history_search: None,
        });
        wait_for("resized browser", || {
            host.panel.widget().width() == size[0] as i32
        });
        for bar in [scroller.hscrollbar(), scroller.vscrollbar()] {
            for orientation in [gtk::Orientation::Horizontal, gtk::Orientation::Vertical] {
                let (min, natural, _, _) = bar.measure(orientation, -1);
                assert!(min >= 0 && natural >= min);
            }
        }
        let deadline = Instant::now() + Duration::from_millis(100);
        let context = glib::MainContext::default();
        while Instant::now() < deadline {
            for _ in 0..32 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    host.retire();
    host.window.destroy();
}

#[test]
#[ignore = "requires a private GTK display"]
fn focus_and_frame_lifecycle_during_appearance_changes() {
    if isolated("focus_and_frame_lifecycle_during_appearance_changes") {
        return;
    }
    use radiance_desktop::theme::Appearance;

    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.AppearanceSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
        search_engine: Default::default(),
        units: Default::default(),
        colors: *Appearance::Light.colors(),
        profile_root: None,
        catalog_available: true,
        profiles: Default::default(),
        enabled: true,
        memory_saver_secs: None,
        expanded: false,
        blocked: false,
        visible: true,
        text_scale: 1.,
        size: [1000, 700],
    };
    let host = Host::new(&application, sink, config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped native shell", || host.window.is_mapped());
    let drive = |duration: Duration| {
        let deadline = Instant::now() + duration;
        let context = glib::MainContext::default();
        while Instant::now() < deadline {
            for _ in 0..32 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            thread::sleep(Duration::from_millis(5));
        }
    };
    for cycle in 0..12 {
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("activated shell", || host.window.is_active());
        let search = named(&host, "radiance-browser-new-tab-address")
            .into_iter()
            .find(|entry| entry.is_mapped())
            .unwrap();
        assert!(search.grab_focus());
        drive(Duration::from_millis(60));

        let target = if cycle % 2 == 0 {
            *Appearance::Dark.colors()
        } else {
            *Appearance::Light.colors()
        };
        let from = config.colors;
        for frame in 1..=10 {
            config.colors = from.blend(target, frame as f32 / 10.);
            host.command(HostCommand::Configure(Box::new(config.clone())));
            drive(Duration::from_millis(18));
        }
        config.text_scale = if cycle % 2 == 0 { 1.5 } else { 1. };
        host.command(HostCommand::Configure(Box::new(config.clone())));
        host.command(HostCommand::Viewport {
            size: config.size,
            scale: 1.,
            history_search: Some((500, cycle % 2 != 0)),
        });
        drive(Duration::from_millis(150));

        host.command(HostCommand::Input(BrowserInput::Focus(false)));
        config.blocked = true;
        host.command(HostCommand::Configure(Box::new(config.clone())));
        wait_for("blocked panel retains allocation", || {
            host.window.is_mapped() && host.panel.widget().is_mapped()
        });
        drive(Duration::from_millis(40));
        config.visible = true;
        config.blocked = false;
        host.command(HostCommand::Configure(Box::new(config.clone())));
        wait_for("revealed panel", || {
            host.window.is_mapped() && host.panel.widget().is_mapped()
        });

        // Switching and closing tabs also removes focused GtkText widgets.
        host.command(HostCommand::Input(BrowserInput::Focus(true)));
        wait_for("reactivated shell", || host.window.is_active());
        named(&host, "radiance-browser-add-tab")[0]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait_for("second tab", || {
            named(&host, "radiance-browser-tab-title").len() == 2
        });
        drive(Duration::from_millis(60));
        named(&host, "radiance-browser-close-tab")[1]
            .clone()
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait_for("closed second tab", || {
            named(&host, "radiance-browser-tab-title").len() == 1
        });
        drive(Duration::from_millis(60));
    }
    host.retire();
    drive(Duration::from_millis(150));
    host.window.destroy();
}

#[test]
#[ignore = "requires built browser helper, software rendering, WebKit and loopback"]
fn saturated_host_acknowledges_retirement_while_a_native_download_is_pending() {
    if isolated("saturated_host_acknowledges_retirement_while_a_native_download_is_pending") {
        return;
    }
    let (sink, failed) = EventSink::new();
    let compositor = private_compositor(&sink, [1000, 700]).unwrap();
    use crate::host::retire_on_channel_failure;
    use radiance_browser::{BlockingRules, Browser, open_ephemeral};
    use radiance_desktop::browser_bridge as bridge;
    use radiance_platform::process::ipc;

    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.DrainSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let config = Config {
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
        size: [1000, 700],
    };
    let host = Host::new(&application, sink.clone(), config, compositor);
    retire_on_channel_failure(&host, failed);
    host.command(HostCommand::Present);
    wait_for("mapped native shell", || host.window.is_mapped());
    let fixture = Fixture::new();
    let main = glib::MainContext::default();
    let offered = Rc::new(RefCell::new(None));
    let rules = BlockingRules::compile(["||ads.example^"]).unwrap();
    let browser = main
        .block_on(open_ephemeral(&rules, {
            let offered = offered.clone();
            move |download, _| {
                offered.replace(Some(download.clone()));
            }
        }))
        .unwrap();
    let holder = gtk::Window::new();
    holder.set_child(Some(browser.widget()));
    browser
        .navigate(&format!("{}download", fixture.url))
        .unwrap();
    wait_for("native transfer waiting for its destination", || {
        offered.borrow().is_some()
    });
    let download = offered.take().unwrap();
    holder.destroy();
    drop(holder);
    drop(browser);
    assert!(Browser::has_active_downloads());
    // Delay the consumer until the queue fills, as for a stalled Iced process.
    for _ in 0..1000 {
        sink.emit(HostEvent::ExpandToggle);
    }
    wait_for("native shell retired", || !host.window.is_visible());
    let (mut reader, mut writer) = ipc::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let output = sink.clone();
    let pump = thread::spawn(move || {
        while let Some(event) = output.next() {
            bridge::write_event(&mut writer, &event).unwrap();
            if matches!(event, HostEvent::Drained) {
                break;
            }
        }
    });
    assert!(matches!(
        bridge::read_event(&mut reader).unwrap(),
        HostEvent::Retired
    ));
    assert!(
        Browser::has_active_downloads(),
        "parent can present its lightweight window before the transfer finishes"
    );
    let dir = glib::mkdtemp(std::env::temp_dir().join("radiance-drain-XXXXXX")).unwrap();
    let chosen = dir.join("chosen.bin");
    let done = Rc::new(Cell::new(false));
    download.connect_finished({
        let done = done.clone();
        move |_| done.set(true)
    });
    download.set_destination(chosen.to_str().unwrap());
    wait_for("native transfer complete", || done.get());
    assert_eq!(std::fs::read(&chosen).unwrap(), b"hello");
    wait_for("retirement grace finished", || pump.is_finished());
    assert!(matches!(
        bridge::read_event(&mut reader).unwrap(),
        HostEvent::Drained
    ));
    pump.join().unwrap();
    assert!(!Browser::has_active_downloads());
    std::fs::remove_file(chosen).unwrap();
    std::fs::remove_dir(dir).unwrap();
    host.window.destroy();
}

/// Opt-in real-site verification with a caller-provided, authorized small file.
/// The isolated browser uses its own ephemeral session; the resulting file is
/// written only by the Radiance transfer engine after the native helper drains.
#[test]
#[ignore = "requires RADIANCE_HANDOFF_TEST_URL, RADIANCE_HANDOFF_TEST_SELECTOR and a private GTK display"]
fn external_download_handoff() {
    if isolated("external_download_handoff") {
        return;
    }
    let url = std::env::var("RADIANCE_HANDOFF_TEST_URL").expect("authorized fixture URL");
    let selector =
        std::env::var("RADIANCE_HANDOFF_TEST_SELECTOR").expect("download control selector");
    let selector = serde_json::to_string(&selector).unwrap();
    let text = std::env::var("RADIANCE_HANDOFF_TEST_TEXT").ok();
    let text = serde_json::to_string(&text).unwrap();
    // Match only a unique, visible, enabled control, never an arbitrary ad or
    // a hidden element. Do not inspect or log token-bearing link attributes.
    let find_control = format!(
        r#"(() => {{
        const label = {text};
        const choices = [...document.querySelectorAll({selector})].filter(e =>
            !e.disabled && e.getAttribute('aria-disabled') !== 'true' &&
            e.getClientRects().length && getComputedStyle(e).visibility === 'visible' &&
            getComputedStyle(e).pointerEvents !== 'none' &&
            (!label || (e.innerText || e.value || '').trim().toUpperCase() === label.toUpperCase()));
        const leaves = choices.filter(e => !choices.some(o => o !== e && e.contains(o)));
        return leaves.length === 1 ? leaves[0] : null;
    }})()"#
    );
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1100, 760]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.ExternalDownloadSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let host = Host::new(
        &application,
        sink.clone(),
        Config {
            external_chrome: false,
            language: radiance_desktop::i18n::Language::Spanish,
            filter_region: bridge::FilterRegion::Spanish,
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
            size: [1100, 760],
        },
        compositor,
    );
    host.command(HostCommand::Present);
    wait_for("mapped external fixture pane", || host.window.is_mapped());
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&url);
    entry.emit_activate();
    wait_for("external WebView instantiated", || {
        active_web(&host).is_some()
    });
    let web = active_web(&host).unwrap();
    let ready = format!("Boolean({find_control})");
    let mut last_diagnostic = Instant::now();
    wait_for("external download button", || {
        let result = Rc::new(RefCell::new(None));
        let callback = result.clone();
        web.evaluate_javascript(
            &ready,
            None,
            None,
            None::<&gio::Cancellable>,
            move |value| {
                callback.replace(Some(value.ok().map(|v| v.to_str().to_string())));
            },
        );
        wait_for("external page DOM", || result.borrow().is_some());
        let found = result.take().flatten().as_deref() == Some("true");
        if !found && last_diagnostic.elapsed() >= Duration::from_secs(10) {
            last_diagnostic = Instant::now();
            println!(
                "External page title: {:?}, loading: {}",
                web.title(),
                web.is_loading()
            );
            if std::env::var("RADIANCE_HANDOFF_TEST_DEBUG").as_deref() == Ok("1")
                && !web.is_loading()
            {
                println!(
                    "External page summary: {}",
                    javascript(&web, "document.body?.innerText.slice(0, 250) ?? ''")
                );
            }
        }
        found
    });
    println!("External download control found");
    // Keep a small in-memory navigation trace only through the authorized
    // click. Report whether the eventual download URL was available before
    // the request; URL values and request header values never reach logs.
    let navigation = Rc::new(RefCell::new(Vec::new()));
    web.connect_decide_policy({
        let navigation = navigation.clone();
        move |_, decision, _| {
            if let Some(action) = decision
                .downcast_ref::<radiance_browser::webkit::NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                && let Some(req) = action.request()
                && let Some(uri) = req.uri()
            {
                let mut trace = navigation.borrow_mut();
                if trace.len() < 16 {
                    trace.push((
                        uri.to_string(),
                        action.navigation_type(),
                        action.is_user_gesture(),
                        action.is_redirect(),
                    ));
                }
            }
            false
        }
    });
    let activate = || {
        let mut offset = None;
        let started = Instant::now();
        let mut diagnosed = false;
        wait_for("visible unoccluded download control", || {
            let location = javascript(
                &web,
                &format!(
                    r#"(() => {{
                const e = {find_control}; if (!e) return 'null';
                e.scrollIntoView({{block:'center', inline:'center', behavior:'instant'}});
                const r = e.getBoundingClientRect();
                for (const fx of [.5,.25,.75]) for (const fy of [.5,.25,.75]) {{
                    const x = r.x + r.width*fx, y = r.y + r.height*fy;
                    const hit = document.elementFromPoint(x,y);
                    if (hit && (hit === e || e.contains(hit))) return JSON.stringify([x,y]);
                }}
                return 'null';
            }})()"#
                ),
            );
            offset = serde_json::from_str::<[f32; 2]>(&location).ok();
            if offset.is_none() && !diagnosed && started.elapsed() >= Duration::from_secs(6) {
                diagnosed = true;
                let hit = javascript(
                    &web,
                    &format!(
                        r#"(() => {{ const e={find_control}; if (!e) return 'missing'; const r=e.getBoundingClientRect(); const h=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2); return JSON.stringify({{tag:h?.tagName,role:h?.getAttribute('role'),insideViewport:r.y<innerHeight&&r.bottom>0}}); }})()"#
                    ),
                );
                println!("Download control not reachable; visible target: {hit}");
                if std::env::var_os("RADIANCE_GTK_SMOKE_SNAPSHOT").is_some() {
                    capture(&host, "external-covered-control");
                }
            }
            offset.is_some()
        });
        let offset = offset.unwrap();
        let bounds = web.compute_bounds(&host.window).unwrap();
        for input in [
            BrowserInput::Focus(true),
            BrowserInput::Pointer(Some([bounds.x() + offset[0], bounds.y() + offset[1]])),
            BrowserInput::Button {
                button: 1,
                pressed: true,
            },
            BrowserInput::Button {
                button: 1,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        println!("External download control activated");
    };
    activate();
    // Some providers enable a second explicit download action only after a
    // countdown. Respect the caller-supplied delay; never refresh or replay a
    // request when the provider has already denied access.
    if let Ok(delay) = std::env::var("RADIANCE_HANDOFF_TEST_SECOND_CLICK_DELAY") {
        let delay = Duration::from_secs(
            delay
                .parse::<u64>()
                .expect("countdown seconds")
                .clamp(1, 30),
        );
        let clicked = Instant::now();
        wait_for("provider countdown and visible second control", || {
            if sink.offered_download().is_some() {
                return true;
            }
            if clicked.elapsed() < delay || active_web(&host).as_ref() != Some(&web) {
                return false;
            }
            let denied = javascript(
                &web,
                "String(/too many requests|access denied|verify you are human|captcha required/i.test(document.body?.innerText ?? ''))",
            );
            assert_ne!(denied, "true", "provider denied the request; no retry");
            javascript(&web, &ready) == "true"
        });
        if sink.offered_download().is_none() {
            let kind = javascript(
                &web,
                &format!(
                    r#"(() => {{ const e = {find_control}; return JSON.stringify({{tag:e?.tagName,explicitDownload:!!e?.hasAttribute('download'),webLink:!!(e?.href && /^https?:/.test(e.href)),query:!!(e?.href && e.href.includes('?')),fileExtension:e?.href&&/^https?:/.test(e.href)?(new URL(e.href).pathname.match(/\.[a-z0-9]{{1,6}}$/i)||[])[0]||null:null}}); }})()"#
                ),
            );
            println!("Second action ready after provider wait; control: {kind}");
            activate();
        }
    }
    drop(web);
    let mut offered = None;
    let mut last_status = Instant::now();
    wait_for("external browser hands off the download", || {
        offered = sink.offered_download();
        if offered.is_none() && last_status.elapsed() >= Duration::from_secs(10) {
            last_status = Instant::now();
            let status = named(&host, "radiance-browser-status")[0]
                .clone()
                .downcast::<gtk::Label>()
                .unwrap();
            if status.is_visible() {
                println!("Browser status: {}", status.label());
            }
        }
        offered.is_some()
    });
    let offer = offered.unwrap();
    let matching = navigation
        .borrow()
        .iter()
        .find(|entry| entry.0 == offer.url)
        .map(|entry| (entry.1, entry.2, entry.3));
    println!(
        "Navigation actions: {}; final URL observed in action: {matching:?}",
        navigation.borrow().len()
    );
    let has_query = glib::Uri::parse(&offer.url, glib::UriFlags::ENCODED)
        .ok()
        .is_some_and(|u| u.query().is_some());
    println!(
        "Native response accepted; query={}, UA={}, referrer={}, cookie={}",
        has_query,
        offer.user_agent.is_some(),
        offer.referer.is_some(),
        offer.cookie.is_some()
    );
    if std::env::var("RADIANCE_HANDOFF_REQUIRE_COOKIE").as_deref() == Ok("1") {
        assert!(
            offer.cookie.is_some(),
            "session cookie did not reach Radiance"
        );
    }
    wait_for("WebKit transfer cancelled", || {
        !radiance_browser::Browser::has_active_downloads()
    });
    button(&host, "radiance-browser-close-tab").emit_clicked();
    host.command(HostCommand::Retire);
    wait_for("external browser helper drained", || sink.drained());
    wait_for("no WebKit helpers remain", || webkit_children().is_empty());
    let folder =
        glib::mkdtemp(std::env::temp_dir().join("radiance-external-handoff-XXXXXX")).unwrap();
    let path = folder.join("downloaded-fixture");
    let destination =
        radiance_desktop::resolve_destination(&offer.url, path.to_str().unwrap()).unwrap();
    let options = radiance_desktop::TransferOptions {
        browser_context: offer.context(),
        ..Default::default()
    };
    let admitted = Cell::new(false);
    let (_, result) = radiance_desktop::download_with_options(
        &offer.url,
        destination,
        None,
        &AtomicBool::new(false),
        &options,
        |update| {
            if let radiance_desktop::TransferUpdate::Progress { total, .. } = update
                && !admitted.replace(true)
            {
                println!("Radiance response accepted; total bytes={total:?}");
            }
        },
    );
    if let Err(ref error) = result {
        println!(
            "Radiance response failed; admitted={}, reason={error}",
            admitted.get()
        );
    }
    let bytes = result.expect("Radiance transfer failed");
    assert!(bytes > 0);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes);
    println!("Radiance downloaded {bytes} bytes to {}", path.display());
    host.window.destroy();
}

/// Native upload controls must emit a request instead of opening a system file
/// dialog. Only explicitly returned files can become visible to the local page.
#[test]
#[ignore = "requires a private GTK display, WebKit and loopback"]
fn native_upload_chooser_returns_only_confirmed_files() {
    if isolated("native_upload_chooser_returns_only_confirmed_files") {
        return;
    }
    let fixture = Fixture::new();
    let (sink, _) = EventSink::new();
    let compositor = private_compositor(&sink, [1100, 760]).unwrap();
    gtk::init().unwrap();
    let application = gtk::Application::new(
        Some("org.radiance.UploadChooserSmoke"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gio::Cancellable>).unwrap();
    let mut config = Config {
        external_chrome: false,
        language: radiance_desktop::i18n::Language::Spanish,
        filter_region: bridge::FilterRegion::Spanish,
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
        size: [1100, 760],
    };
    let host = Host::new(&application, sink.clone(), config.clone(), compositor);
    host.command(HostCommand::Present);
    wait_for("mapped upload pane", || host.window.is_mapped());
    let entry = named(&host, "radiance-browser-new-tab-address")[0]
        .clone()
        .downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(&fixture.url);
    entry.emit_activate();
    wait_for("native upload view", || {
        active_web(&host).is_some_and(|w| {
            !w.is_loading() && w.title().as_deref() == Some("Radiance Wayland fixture")
        })
    });
    let web = active_web(&host).unwrap();
    const HTML: &str = r#"<!doctype html><title>Upload fixture</title>
    <style>input{display:block;width:300px;height:36px;margin:20px}</style>
    <input id="single" type="file"><input id="multi" type="file" multiple>
    <input id="cancel" type="file"><input id="retire" type="file">
    <script>
    window.received = {};
    for (const input of document.querySelectorAll('input')) {
        input.addEventListener('change', async () => {
            window.received[input.id] = await Promise.all([...input.files].map(async f => [f.name, await f.text()]));
        });
    }
    </script>"#;
    web.load_html(HTML, Some(&fixture.url));
    wait_for("upload fixture loaded", || {
        !web.is_loading() && web.title().as_deref() == Some("Upload fixture")
    });
    let folder = glib::mkdtemp(std::env::temp_dir().join("radiance-upload-XXXXXX")).unwrap();
    let a = folder.join("first.txt");
    let b = folder.join("second.txt");
    let private = folder.join("not-selected.txt");
    std::fs::write(&a, "alpha").unwrap();
    std::fs::write(&b, "beta").unwrap();
    std::fs::write(&private, "never selected").unwrap();
    let choose = |selector: &str, previous: u64, multiple: bool| {
        let location = javascript(
            &web,
            &format!(
                "(() => {{ const r = document.getElementById('{selector}').getBoundingClientRect(); return JSON.stringify([r.x + 30, r.y + r.height / 2]); }})()"
            ),
        );
        let offset: [f32; 2] = serde_json::from_str(&location).unwrap();
        let bounds = web.compute_bounds(&host.window).unwrap();
        for input in [
            BrowserInput::Focus(true),
            BrowserInput::Pointer(Some([bounds.x() + offset[0], bounds.y() + offset[1]])),
            BrowserInput::Button {
                button: 1,
                pressed: true,
            },
            BrowserInput::Button {
                button: 1,
                pressed: false,
            },
        ] {
            host.command(HostCommand::Input(input));
        }
        wait_for("WebKit emits user file chooser request", || {
            sink.offered_upload().is_some_and(|(id, _)| id > previous)
        });
        let (id, actual_multiple) = sink.offered_upload().unwrap();
        assert_eq!(actual_multiple, multiple);
        id
    };
    let respond = |id, paths: &[&std::path::Path]| {
        host.command(HostCommand::UploadResult {
            id,
            files: bridge::UploadFiles(
                paths
                    .iter()
                    .map(|p| p.to_str().unwrap().to_owned())
                    .collect(),
            ),
        });
    };
    let single = choose("single", 0, false);
    // The parent opens its explorer, temporarily blocking the invisible
    // WebKit widget; selecting files must still complete the outstanding request.
    config.blocked = true;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    assert!(host.panel.widget().is_visible());
    respond(single, &[&a]);
    config.blocked = false;
    host.command(HostCommand::Configure(Box::new(config.clone())));
    wait_for("page receives the one selected synthetic file", || {
        javascript(&web, "JSON.stringify(received.single ?? [])") == r#"[["first.txt","alpha"]]"#
    });

    let multi = choose("multi", single, true);
    // A late response for the prior chooser must not complete this one.
    respond(single, &[&private]);
    assert_eq!(
        javascript(
            &web,
            "String(document.getElementById('multi').files.length)"
        ),
        "0"
    );
    respond(multi, &[&a, &b]);
    wait_for(
        "page reads both explicitly selected synthetic files",
        || {
            javascript(&web, "JSON.stringify(received.multi ?? [])")
                == r#"[["first.txt","alpha"],["second.txt","beta"]]"#
        },
    );

    let cancel = choose("cancel", multi, false);
    respond(cancel, &[]);
    assert_eq!(
        javascript(
            &web,
            "String(document.getElementById('cancel').files.length)"
        ),
        "0"
    );

    let pending = choose("retire", cancel, false);
    // Navigating to a new document invalidates the request even when the
    // URI stays unchanged. The parent must receive a cancellation.
    web.load_html(HTML, Some(&fixture.url));
    wait_for("navigation cancels upload chooser", || {
        sink.upload_cancelled(pending)
    });
    wait_for("replacement upload page", || {
        !web.is_loading() && web.title().as_deref() == Some("Upload fixture")
    });
    respond(pending, &[&private]);
    assert_eq!(
        javascript(
            &web,
            "String([...document.querySelectorAll('input')].every(e => e.files.length === 0))"
        ),
        "true"
    );

    let retired = choose("retire", pending, false);
    host.command(HostCommand::Retire);
    respond(retired, &[&private]);
    wait_for(
        "browser host drains after pending chooser retirement",
        || sink.drained(),
    );
    // Keeping the synthetic WebView alive just for this assertion proves that
    // its retired request was cancelled before discarding the stale response.
    assert_eq!(
        javascript(
            &web,
            "String(document.getElementById('retire').files.length)"
        ),
        "0"
    );
    drop(web);
    std::fs::remove_dir_all(folder).unwrap();
    host.window.destroy();
}

/// Validate the complete official uBlock snapshot aggregate with WebKit's
/// actual filter compiler in the private compositor, without external pages.
#[test]
#[ignore = "requires private display and RADIANCE_UBO_NATIVE_DIR from the snapshot conversion test"]
fn official_ubo_snapshot_compiles_in_native_webkit() {
    let path = std::env::var_os("RADIANCE_UBO_NATIVE_DIR").expect("native filter directory");
    if isolated("official_ubo_snapshot_compiles_in_native_webkit") {
        return;
    }
    let (sink, _failed) = EventSink::new();
    let _compositor = private_compositor(&sink, [800, 600]).unwrap();
    gtk::init().expect("GTK native initialization");
    let mut paths: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    let rules: Vec<_> = paths
        .into_iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    assert!(!rules.is_empty());
    let filter = glib::MainContext::default()
        .block_on(radiance_browser::Browser::prepare_rule_parts(&rules))
        .expect("WebKit must compile the official snapshot aggregate");
    let browser = radiance_browser::open_prepared_profile(
        filter,
        radiance_browser::SessionProfile::Ephemeral,
        |_, _| {},
    )
    .expect("WebKit must activate the compiled filter in an ephemeral browser");
    assert!(browser.widget().network_session().unwrap().is_ephemeral());
}

/// Network and cosmetic rules from every filter part must be active, while
/// the common exception suffix must remain effective in each native list.
#[test]
#[ignore = "requires private display, system WebKit and loopback"]
fn native_filter_partitions_preserve_global_exceptions() {
    if isolated("native_filter_partitions_preserve_global_exceptions") {
        return;
    }
    let (sink, _failed) = EventSink::new();
    let _compositor = private_compositor(&sink, [800, 600]).unwrap();
    gtk::init().unwrap();
    let fixture = Fixture::new();
    let parts: Vec<Vec<u8>> = ["a", "b"].iter().map(|part| {
        serde_json::to_vec(&serde_json::json!([
            {"trigger":{"url-filter": format!("/blocked-{part}")},"action":{"type":"block"}},
            {"trigger":{"url-filter": format!("/allowed-{part}")},"action":{"type":"block"}},
            {"trigger":{"url-filter":".*"},"action":{"type":"css-display-none", "selector": format!(".ad-{part}")}},
            {"trigger":{"url-filter":"/allowed-"},"action":{"type":"ignore-previous-rules"}}
        ])).unwrap()
    }).collect();
    let context = glib::MainContext::default();
    let filter = context
        .block_on(radiance_browser::Browser::prepare_rule_parts(&parts))
        .unwrap();
    let browser = radiance_browser::open_prepared_profile(
        filter,
        radiance_browser::SessionProfile::Ephemeral,
        |_, _| {},
    )
    .unwrap();
    let web = browser.widget();
    let window = gtk::Window::new();
    window.set_child(Some(web));
    window.present();
    let html = r#"<!doctype html><title>Filter partitions</title>
        <div class="ad-a">advertisement A</div><div class="ad-b">advertisement B</div>
        <script>window.results = []; Promise.all(['blocked-a','allowed-a','blocked-b','allowed-b'].map(async name => {
            try { return (await fetch('/'+name)).ok; } catch { return false; }
        })).then(values => { window.results = values; });</script>"#;
    let verify = || {
        web.load_html(html, Some(&fixture.url));
        wait_for("partition fixture loaded", || {
            !web.is_loading() && web.title().as_deref() == Some("Filter partitions")
        });
        wait_for("partition fixture fetched all requests", || {
            javascript(web, "String(window.results.length)") == "4"
        });
        assert_eq!(
            javascript(web, "JSON.stringify(window.results)"),
            "[false,true,false,true]"
        );
        assert_eq!(
            javascript(
                web,
                "[...document.querySelectorAll('.ad-a,.ad-b')].map(e=>getComputedStyle(e).display).join(',')"
            ),
            "none,none"
        );
    };
    verify();
    // A successful first part followed by an invalid second part must not
    // expose a partially refreshed filter group or remove existing protection.
    let invalid_parts = vec![parts[0].clone(), b"not-json".to_vec()];
    assert!(
        context
            .block_on(browser.prepare_filter_parts(&invalid_parts))
            .is_err()
    );
    verify();
    window.destroy();
}

#[test]
#[ignore = "requires private display and system WebKit"]
fn cosmetic_exceptions_respect_selector_and_domain() {
    use radiance_browser::{BlockingRules, open_ephemeral};
    if isolated("cosmetic_exceptions_respect_selector_and_domain") {
        return;
    }
    let (sink, _failed) = EventSink::new();
    let _compositor = private_compositor(&sink, [800, 600]).unwrap();
    gtk::init().unwrap();
    let rules = BlockingRules::compile([
        "##.banner\n##.unrelated\nallowed.example#@#.banner\nother.example#@#[class^=\"css-\"]",
    ])
    .unwrap();
    let browser = glib::MainContext::default()
        .block_on(open_ephemeral(&rules, |_, _| {}))
        .unwrap();
    let web = browser.widget();
    let window = gtk::Window::new();
    window.set_child(Some(web));
    window.present();
    for (index, (host, banner_visible)) in [
        ("allowed.example", true),
        ("sub.allowed.example", true),
        ("notallowed.example", false),
        ("unrelated.example", false),
    ]
    .into_iter()
    .enumerate()
    {
        let title = format!("Cosmetic exception fixture {index}");
        let html = format!(
            "<!doctype html><title>{title}</title><main class='css-content'><div class='banner'>advert</div><div class='unrelated'>unrelated advert</div><p>Content</p></main>"
        );
        web.load_html(&html, Some(&format!("https://{host}/")));
        wait_for("cosmetic exception fixture", || {
            !web.is_loading() && web.title().as_deref() == Some(title.as_str())
        });
        assert_eq!(
            javascript(
                web,
                "getComputedStyle(document.querySelector('.banner')).display === 'none' ? 'hidden' : 'visible'"
            ),
            if banner_visible { "visible" } else { "hidden" }
        );
        assert_eq!(
            javascript(
                web,
                "getComputedStyle(document.querySelector('.unrelated')).display"
            ),
            "none"
        );
        assert_eq!(
            javascript(
                web,
                "getComputedStyle(document.querySelector('main')).display"
            ),
            "block"
        );
    }
    window.destroy();
}

#[test]
#[ignore = "requires a private display, system WebKit and loopback"]
fn native_denyallow_and_persistent_cache() {
    if isolated("native_denyallow_and_persistent_cache") {
        return;
    }
    let (sink, _) = EventSink::new();
    let _compositor = private_compositor(&sink, [800, 600]).unwrap();
    gtk::init().unwrap();
    let fixture = Fixture::new();
    let catalog = radiance_browser::BlockingRules::compile([
        "||ads.invalid^$image\n*$script,3p,denyallow=127.0.0.1,domain=files.example",
    ])
    .unwrap();
    assert_eq!(catalog.native_parts().len(), 2);
    let root =
        glib::mkdtemp(std::env::temp_dir().join("radiance-native-cache-smoke-XXXXXX")).unwrap();
    let directory = root.join("browser-filters");
    let ctx = glib::MainContext::default();
    let prepared = ctx
        .block_on(radiance_browser::prepare_protection_cached(
            &catalog,
            Some(&directory),
        ))
        .unwrap();
    let manifest = || {
        let base = directory.join("native-v1");
        (0..4)
            .filter_map(|i| {
                let path = base.join(format!("slot-{i}.lock"));
                let bytes = std::fs::read(&path).ok()?;
                if bytes.is_empty() {
                    return None;
                }
                Some((
                    path.clone(),
                    bytes,
                    std::fs::metadata(path).ok()?.modified().ok()?,
                ))
            })
            .collect::<Vec<_>>()
    };
    let first = manifest();
    assert_eq!(
        first.len(),
        1,
        "cold preparation published an intact cache slot"
    );
    drop(prepared);
    let warm = ctx
        .block_on(radiance_browser::prepare_protection_cached(
            &catalog,
            Some(&directory),
        ))
        .unwrap();
    assert_eq!(
        manifest(),
        first,
        "warm cache loaded without rewriting its publication marker"
    );
    let browser = radiance_browser::open_prepared_profile(
        warm,
        radiance_browser::SessionProfile::Ephemeral,
        |_, _| {},
    )
    .unwrap();
    let web = browser.widget();
    let window = gtk::Window::new();
    window.set_child(Some(web));
    window.present();
    let allowed = format!("{}denyallow-script", fixture.url);
    let blocked = allowed.replace("127.0.0.1", "localhost");
    let page = format!(
        r#"<!doctype html><title>Native denyallow</title>
    <script>window.statuses=[];window.executedScripts=0;
    for(const src of ['{allowed}','{blocked}']){{
      const s=document.createElement('script');
      s.onload=()=>window.statuses.push('loaded');s.onerror=()=>window.statuses.push('blocked');
      s.src=src;document.head.append(s);
    }}</script>"#
    );
    web.load_html(&page, Some("http://files.example/"));
    wait_for("both script decisions", || {
        javascript(web, "String(window.statuses?.length || 0)") == "2"
    });
    assert_eq!(
        javascript(web, "JSON.stringify(window.statuses.sort())"),
        r#"["blocked","loaded"]"#
    );
    assert_eq!(javascript(web, "String(window.executedScripts)"), "1");
    window.set_child(None::<&gtk::Widget>);
    window.destroy();
    drop(browser);
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "smoke_pinned.rs"]
mod pinned;

#[path = "smoke_hover_card.rs"]
mod hover_card;

#[path = "smoke_profile_release.rs"]
mod profile_release;

#[path = "smoke_raw_download.rs"]
mod raw_download;

#[path = "smoke/direct_download.rs"]
mod direct_download;

#[path = "smoke_retirement.rs"]
mod retirement;

#[path = "smoke/fractional_scale.rs"]
mod fractional_scale;

#[path = "smoke/accessibility.rs"]
mod accessibility;

#[path = "smoke/shortcuts.rs"]
mod shortcuts;

mod filter_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/rust/fixtures/browser/filter_cache.rs"
    ));
}

#[path = "smoke/external_chrome.rs"]
mod external_chrome;
#[path = "smoke/separators.rs"]
mod separators;
