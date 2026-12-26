//! Serve one synthetic web form on loopback only.
use super::WAIT;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};
/// Navigate from an already-visible Home to a synthetic, fully rendered page.
/// Confirm the exact address before pressing Enter: a failed clipboard pass
/// must never be converted into a network search.
pub(super) fn open_form(seat: &super::Seat, home: [f32; 2]) -> [f32; 2] {
    seat.click(home);
    seat.shortcut(30);
    let (url, fixture) = serve();
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    let point = seat.wait("loopback form rendered by WebKit", |f| {
        f.marker([255, 0, 255])
    });
    fixture.join().unwrap();
    point
}
pub(super) fn serve() -> (String, thread::JoinHandle<()>) {
    serve_page(false, None)
}
#[cfg(feature = "clipboard-fixture")]
pub(super) fn serve_selection() -> (String, thread::JoinHandle<()>) {
    serve_page(true, None)
}
pub(super) fn serve_visual(html: &'static str) -> (String, thread::JoinHandle<()>) {
    serve_page(false, Some(html))
}
fn serve_page(selection: bool, custom: Option<&'static str>) -> (String, thread::JoinHandle<()>) {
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
                    let html = if let Some(custom) = custom {
                        custom
                    } else if selection {
                        r##"<!doctype html><meta charset=utf-8><title>Selection fixture</title>
                    <style>body{background:#173c56;margin:0}
                    input{position:absolute;top:45%;left:20%;width:60%;height:42px;background:#ff00ff}
                    a{position:absolute;top:18%;left:20%;width:60%;height:42px;background:#00bccc;display:block}</style>
                    <input aria-label="Synthetic selection" oninput="this.style.background=this.value==='primary 東京'?'#23df71':this.value==='standard ñ'?'#eea241':'#ff00ff'">
                    <a href="#middle-test" onauxclick="if(event.isTrusted&amp;&amp;event.button===1){event.preventDefault();this.style.background='#08e155'}">Synthetic link</a>"##
                    } else {
                        r#"<!doctype html><html><meta charset="utf-8"><title>Input parity</title>
                    <style>body{background:#173c56;margin:0}
                    input{position:absolute;top:45%;left:20%;width:60%;height:42px;background:#ff00ff}</style>
                    <input aria-label="Synthetic text field">
                    <div id="repeat" style="position:absolute;top:8%;left:10%;width:60%;height:36px;background:#212121"></div>
                    <div id="released" style="position:absolute;top:16%;left:10%;width:60%;height:36px;background:#212121"></div>
                    <div id="refocus" style="position:absolute;top:24%;left:10%;width:60%;height:36px"></div>
                    <script>
                    const marker = document.getElementById('repeat');
                    const released = document.getElementById('released');
                    const field = document.querySelector('input');
                    // This marker belongs only to the trusted click that follows
                    // losing window focus with this same field already in use.
                    let clicked = false, leftWindow = false;
                    window.addEventListener('blur', () => { leftWindow = clicked; });
                    field.addEventListener('click', event => {
                        if (!event.isTrusted || document.activeElement !== field) return;
                        if (leftWindow) {
                            leftWindow = false;
                            document.getElementById('refocus').style.background = '#0bcfa7';
                        }
                        clicked = true;
                    });
                    let releases = 0, aCount = 0;
                    marker.style.background = '#9543dd';
                    field.addEventListener('input', () => {
                        const value = field.value;
                        // A single physical press producing multiple characters
                        // is evidence of GTK/WebKit repeat even if WebKit omits
                        // KeyboardEvent.repeat for a synthesized native event.
                        if (/\u00f1{2,}/.test(value)) marker.style.background = '#0bf246';
                        if (value.includes(';')) marker.style.background = '#f2b10b';
                        const count = (value.match(/a/g) || []).length;
                        if (count > aCount) {
                            aCount = count;
                            // Delay of the previous repeat configuration was 250 ms.
                            // Run the assertion in the actual document.
                            if (count === 1) setTimeout(() => {
                                marker.style.background = aCount === 1 ? '#1389fd' : '#ec092a';
                            }, 700);
                            else marker.style.background = '#ec092a';
                        }
                    });
                    document.addEventListener('keyup', e => {
                        if (e.code === 'Semicolon' || e.key === ';' || e.key === '\u00f1') {
                            releases++; released.style.background = releases === 1 ? '#0bc7f2' : '#ba0bf2';
                        }
                    });
                    </script></html>"#
                    };
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", html.len(), html).unwrap();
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
