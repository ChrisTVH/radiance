//! Count requests from the first real document, on loopback only.
use std::{
    io::{self, BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const DOCUMENT: &str = r##"<!doctype html><meta charset=utf-8><link rel=icon href="data:,">
<style>body{background:#173c56}input{position:absolute;top:45%;left:20%;width:60%;height:42px;background:#bb0011}</style>
<input aria-label="Local lifecycle probe"><script>
const run = async () => {
  let denied = false;
  try { await fetch('/radiance-startup-blocked'); } catch (_) { denied = true; }
  const ok = (await fetch('/control')).ok;
  if (denied && ok) document.querySelector('input').style.background = '#ff00ff';
};
run();
</script>"##;

#[derive(Default)]
struct Counts {
    main: AtomicUsize,
    denied: AtomicUsize,
    control: AtomicUsize,
    stop: AtomicBool,
}

pub(super) struct Server {
    pub(super) url: String,
    counts: Arc<Counts>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub(super) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/first", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let counts = Arc::new(Counts::default());
        let worker = Arc::clone(&counts);
        let handle = thread::spawn(move || {
            while !worker.stop.load(Ordering::Acquire) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("private fixture: {e}"),
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                use io::Read;
                let mut reader = BufReader::new((&stream).take(8192));
                let n = reader.read_until(b'\n', &mut request).unwrap();
                if n == 0 {
                    continue;
                }
                assert!(request.ends_with(b"\r\n"), "invalid private request");
                let path = request.split(|b| *b == b' ').nth(1).unwrap();
                let (code, body) = match path {
                    b"/first" => {
                        worker.main.fetch_add(1, Ordering::Release);
                        ("200 OK", DOCUMENT)
                    }
                    b"/radiance-startup-blocked" => {
                        worker.denied.fetch_add(1, Ordering::Release);
                        ("200 OK", "")
                    }
                    b"/control" => {
                        worker.control.fetch_add(1, Ordering::Release);
                        ("200 OK", "")
                    }
                    _ => ("404 Not Found", ""),
                };
                loop {
                    request.clear();
                    let n = reader.read_until(b'\n', &mut request).unwrap();
                    assert!(n > 0, "unfinished private headers");
                    if request == b"\r\n" {
                        break;
                    }
                }
                write!(stream, "HTTP/1.1 {code}\r\nContent-Type: text/html;charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self {
            url,
            counts,
            thread: Some(handle),
        }
    }
    pub(super) fn hits(&self) -> [usize; 3] {
        [&self.counts.main, &self.counts.denied, &self.counts.control]
            .map(|n| n.load(Ordering::Acquire))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.counts.stop.store(true, Ordering::Release);
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
