//! Serve one synthetic web form on loopback only.
use super::WAIT;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};
pub(super) fn serve() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let fixture = thread::spawn(move || {
        let deadline = Instant::now() + WAIT;
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                        let mut chunk = [0; 1024];
                        let n = stream.read(&mut chunk).unwrap();
                        assert!(n > 0 && request.len() + n <= 8192);
                        request.extend_from_slice(&chunk[..n]);
                    }
                    assert!(request.starts_with(b"GET / HTTP/"));
                    let html = r#"<!doctype html><html><title>Input parity</title>
                    <style>body{background:#173c56;margin:0}
                    input{position:absolute;top:45%;left:20%;width:60%;height:42px;background:#ff00ff}</style>
                    <input aria-label="Synthetic text field"></html>"#;
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", html.len(), html).unwrap();
                    return;
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(err) => panic!("local fixture: {err}"),
            }
        }
    });
    (url, fixture)
}
