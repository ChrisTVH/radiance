use super::*;
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::TcpListener,
};

#[test]
fn pending_job_checks_headers_without_starting_the_transfer() {
    check_pending_filename(false, false);
}

#[test]
fn pending_filename_probe_uses_the_configured_proxy() {
    check_pending_filename(true, false);
}

#[test]
fn pending_filename_probe_uses_the_proxy_session_credentials() {
    check_pending_filename(true, true);
}

fn check_pending_filename(proxied: bool, authenticated: bool) {
    let suffix = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("radiance-filename-{}-{suffix}", std::process::id()));
    let profile = Profile::open(&root).unwrap();
    let output = root.join("destination");
    fs::create_dir(&output).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let authority = listener.local_addr().unwrap();
    let endpoint = format!("http://{authority}");
    let direct = proxied.then(|| {
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        origin.set_nonblocking(true).unwrap();
        origin
    });
    let origin_address = direct
        .as_ref()
        .map_or(authority, |origin| origin.local_addr().unwrap());
    let url = format!("http://{origin_address}/jkol9vclf9bu");
    let request_target = if proxied {
        url.clone()
    } else {
        "/jkol9vclf9bu".into()
    };
    let origin = std::thread::spawn(move || {
        let limit = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < limit =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("filename fixture: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        assert!(line.starts_with(&format!("HEAD {request_target} HTTP/")));
        let mut proxy_auth = None;
        while !line.is_empty() && line != "\r\n" {
            line.clear();
            stream.read_line(&mut line).unwrap();
            if let Some((name, value)) = line.split_once(':') {
                assert!(!name.eq_ignore_ascii_case("authorization"));
                if name.eq_ignore_ascii_case("proxy-authorization") {
                    proxy_auth = Some(value.trim().to_owned());
                }
            }
        }
        assert_eq!(
            proxy_auth.as_deref(),
            authenticated.then_some("Basic dXNlcjpwYXNz")
        );
        stream.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nContent-Disposition: attachment; filename=\"guide.pdf\"\r\nConnection: close\r\n\r\n").unwrap();
    });
    let mut app = App::with_profile(Engine::Real, Some(profile.clone()));
    if proxied {
        app.preferences.proxy =
            crate::profile::proxy::ProxySettings::Manual(crate::profile::proxy::ManualProxy {
                endpoint,
                http: true,
                https: true,
                requires_auth: authenticated,
            });
        if authenticated {
            app.proxy_credentials.shared =
                Some(radiance_http::ProxyCredentials::new("user", "pass").unwrap());
        }
    }
    app.draft = Some(Draft {
        url,
        destination: output.to_str().unwrap().into(),
        configured_destination: true,
        ..Draft::default()
    });
    let now = now_seconds();
    let _task = app.queue_draft_at(now + 120, now);
    let id = app.schedule_queue[0].id;
    assert_eq!(app.schedule_name_in_flight, Some(id));
    assert!(app.schedule_queue[0].name_probe.is_none());
    assert!(!app.active());
    origin.join().unwrap();
    if let Some(direct) = direct {
        assert_eq!(
            direct.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    assert!(fs::read_dir(&output).unwrap().next().is_none());

    // Feed the worker's result through the actual app message handler.
    let _ = app.update(Message::ScheduleNameChecked(id, Some("guide.pdf".into())));
    assert_eq!(
        crate::ui::dialogs::schedule::queue_name(app.scheduled_rows()[0], &Language::Spanish),
        "guide.pdf",
    );
    assert_eq!(app.schedule_queue[0].when, now + 120);
    assert!(!app.schedule_queue[0].launched);
    drop(app);
    let mut app = App::with_profile(Engine::Real, Some(profile));
    assert_eq!(
        app.schedule_queue[0].name_probe,
        Some(Some("guide.pdf".into()))
    );
    assert_eq!(app.probe_next_schedule_name().units(), 0);
    drop(app);
    fs::remove_dir_all(root).unwrap();
}
