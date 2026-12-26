//! Actual browser response -> encrypted manager spool -> Iced history.
//! The local server counts every file request and requires an HttpOnly cookie.
use super::{SIZE, Session, history_field, open_browser};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const BODY_SIZE: usize = 512 * 1024;
const SECRET: &str = "native-fixture-http-only";
const HTML: &str = r#"<!doctype html><meta charset=utf-8><link rel=icon href="data:,">
<style>body {background:#173c56} a {display:block;position:absolute;top:35%;left:10%;width:80%;height:55px;background:#e711c1;color:black}</style>
<a href="/payload?token=native-fixture">Download</a>"#;

#[derive(Default)]
struct Counts {
    requests: AtomicUsize,
    authorized: AtomicUsize,
    unexpected: AtomicUsize,
    stop: AtomicBool,
}
struct Server {
    url: String,
    counts: Arc<Counts>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new() -> Self {
        Self::with_delay(Duration::from_millis(12))
    }

    fn with_delay(delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/page", listener.local_addr().unwrap());
        let counts = Arc::new(Counts::default());
        let shared = Arc::clone(&counts);
        let worker = thread::spawn(move || {
            while !shared.stop.load(Ordering::Acquire) {
                let (mut stream, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("fixture listener: {e}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&stream);
                if reader.read_line(&mut request).unwrap_or(0) == 0 {
                    continue;
                }
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line.to_ascii_lowercase());
                    if headers.len() > 16_384 {
                        break;
                    }
                }
                drop(reader);
                if request.starts_with("GET /page ") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nSet-Cookie: session={SECRET}; Path=/; HttpOnly\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{HTML}",
                        HTML.len()
                    );
                } else if request.contains("/payload?token=native-fixture") {
                    shared.requests.fetch_add(1, Ordering::Release);
                    if request.starts_with("GET ")
                        && headers.contains(&format!("cookie: session={SECRET}"))
                        && !headers.contains("range:")
                    {
                        shared.authorized.fetch_add(1, Ordering::Release);
                        if write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture-native.bin\r\nContent-Length: {BODY_SIZE}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n").is_ok() {
                            for _ in 0..128 {
                                if stream.write_all(&[0x5a; BODY_SIZE / 128]).is_err() { break; }
                                thread::sleep(delay);
                            }
                        }
                    } else {
                        shared.unexpected.fetch_add(1, Ordering::Release);
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        Self {
            url,
            counts,
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.counts.stop.store(true, Ordering::Release);
        let _ = self.worker.take().unwrap().join();
    }
}

fn accept_native_offer(session: &Session, url: &str, destination: &std::path::Path) {
    let seat = &session.seat;
    let (_, toolbar) = seat.wait("history before opening browser", history_field);
    open_browser(seat, toolbar);
    // The compact browser places the new mode toggle immediately before
    // expand and hide. Verify semantic status colors before navigating.
    let toggle = [SIZE[0] as f32 - 97., 57.];
    seat.wait("default HTTP mode green", |frame| {
        let (x, y) = (toggle[0] as u32, toggle[1] as u32);
        ((x - 15..x + 15)
            .flat_map(|x| (y - 15..y + 15).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                frame
                    .pixel(x, y)
                    .into_iter()
                    .zip([159, 190, 128])
                    .all(|(a, b)| a.abs_diff(b) < 12)
            })
            .count()
            > 12)
            .then_some(())
    });
    seat.capture("native-mode-off");
    seat.click(toggle);
    seat.move_pointer([SIZE[0] as f32 - 190., 150.]);
    seat.wait("native mode selected", |frame| {
        let x = toggle[0] as u32;
        let y = toggle[1] as u32;
        ((x - 15..x + 15)
            .flat_map(|x| (y - 15..y + 15).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                frame
                    .pixel(x, y)
                    .into_iter()
                    .zip([201, 127, 120])
                    .all(|(a, b)| a.abs_diff(b) < 10)
            })
            .count()
            > 12)
            .then_some(())
    });
    seat.capture("native-mode-on");
    let address = seat.wait("cold browser address after mode toggle", |frame| {
        frame.field(SIZE[0] / 2, SIZE[0], 200, 650)
    });
    seat.click(address);
    seat.paste(url);
    seat.key(28);
    let link = seat.wait("native download link", |frame| frame.marker([231, 17, 193]));
    seat.click(link);
    // The original request is already made, but the native writer does not
    // receive a destination until this Iced form is submitted.
    seat.wait("native destination form", |frame| {
        frame.field_bounds(SIZE[0] / 4, SIZE[0] * 3 / 4, SIZE[1] / 4, SIZE[1] * 3 / 4)
    });
    seat.capture("native-offer");
    assert!(!destination.exists());
    // The form deliberately focuses the destination field.
    seat.shortcut(30);
    seat.paste(destination.to_str().unwrap());
    seat.copy(destination.to_str().unwrap());
    seat.key(28);
}

fn wait_native_cleanup(profile: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let native = profile.join("native-downloads");
        let folders: Vec<_> = fs::read_dir(&native)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .collect();
        let empty = !folders.is_empty()
            && folders.iter().all(|entry| {
                fs::read_dir(entry.path().join("ciphertext")).is_ok_and(|items| {
                    items.flatten().all(|leaf| {
                        matches!(
                            leaf.file_name().to_str(),
                            Some("gocryptfs.conf" | "gocryptfs.diriv")
                        )
                    })
                })
            });
        let receipt_remains = fs::read_dir(profile).unwrap().flatten().any(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some("native-publication")
        });
        if empty && !receipt_remains {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "native payload or receipt remained after terminal cleanup"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "private Wayland, synthetic keyring, FUSE and local HTTP fixture"]
fn original_response_is_published_once_with_http_only_cookie() {
    let server = Server::new();
    let session = Session::start();
    let seat = &session.seat;
    let destination = session.root().join("native-result.bin");
    accept_native_offer(&session, &server.url, &destination);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if destination.is_file() && fs::metadata(&destination).unwrap().len() == BODY_SIZE as u64 {
            break;
        }
        if Instant::now() >= deadline {
            seat.capture("native-publication-timeout");
            panic!(
                "native file did not publish: requests={}, authorized={}, unexpected={}",
                server.counts.requests.load(Ordering::Acquire),
                server.counts.authorized.load(Ordering::Acquire),
                server.counts.unexpected.load(Ordering::Acquire)
            );
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fs::read(&destination).unwrap(), vec![0x5a; BODY_SIZE]);
    assert_eq!(server.counts.requests.load(Ordering::Acquire), 1);
    assert_eq!(server.counts.authorized.load(Ordering::Acquire), 1);
    assert_eq!(server.counts.unexpected.load(Ordering::Acquire), 0);
    let profile = session.root().join("state/radiance");
    let history_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let durable = fs::read_dir(&profile).unwrap().flatten().any(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some("history")
                && fs::read_to_string(entry.path())
                    .is_ok_and(|text| text.contains("native-result.bin") && text.contains("done"))
        });
        if durable {
            break;
        }
        assert!(
            Instant::now() < history_deadline,
            "native history not durable"
        );
        thread::sleep(Duration::from_millis(50));
    }
    wait_native_cleanup(&profile);
    seat.capture("native-completed");
    // The final file is a new, byte-only inode, never the WebKit spool.
    let output = std::process::Command::new("python3")
        .args([
            "-c",
            "import os,sys; assert 'user.xdg.origin.url' not in os.listxattr(sys.argv[1])",
            destination.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(output.success());
    session.quit();
}

#[test]
#[ignore = "private Wayland, synthetic keyring, FUSE and local HTTP fixture"]
fn cancelled_native_writer_does_not_publish_or_replay() {
    let server = Server::with_delay(Duration::from_millis(85));
    let session = Session::start();
    let destination = session.root().join("native-cancelled.bin");
    let profile = session.root().join("state/radiance");
    accept_native_offer(&session, &server.url, &destination);
    // A partial response must have reached the encrypted native writer before
    // cancellation: a dismissed destination form would not exercise cleanup.
    let base = profile.join("native-downloads");
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let writing = fs::read_dir(&base)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let mount = entry.path().join("mount");
                ["body", "body.wkdownload"]
                    .iter()
                    .any(|name| fs::metadata(mount.join(name)).is_ok_and(|m| m.len() > 0))
            });
        if writing {
            break;
        }
        assert!(Instant::now() < deadline, "native writer did not start");
        thread::sleep(Duration::from_millis(50));
    }
    session.seat.capture("native-before-cancel");
    session.seat.click([494., 556.]);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let cancelled = fs::read_dir(&profile).unwrap().flatten().any(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some("history")
                && fs::read_to_string(entry.path()).is_ok_and(|text| {
                    text.contains("native-cancelled.bin")
                        && text.lines().any(|line| line == "cancelled")
                })
        });
        if cancelled {
            break;
        }
        assert!(Instant::now() < deadline, "native cancellation not durable");
        thread::sleep(Duration::from_millis(50));
    }
    assert!(!destination.exists());
    assert_eq!(server.counts.requests.load(Ordering::Acquire), 1);
    assert_eq!(server.counts.authorized.load(Ordering::Acquire), 1);
    assert_eq!(server.counts.unexpected.load(Ordering::Acquire), 0);
    wait_native_cleanup(&profile);
    session.seat.capture("native-cancelled");
    session.quit();
}
