use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use radiance_http::{
    Error, ManualRoute, ProxyCredentials, ProxyPolicy, RangeClient, UserAgent,
    get_range_with_proxy, get_with_proxy, probe_filename_with_proxy,
};

const FULL: &str = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"same\"\r\nContent-Disposition: attachment; filename=\"fixture.bin\"\r\nConnection: close\r\n\r\n";
const PART: &str = "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"same\"\r\nConnection: close\r\n\r\ndef";

fn listener() -> TcpListener {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                return stream;
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => panic!("loopback listener did not accept: {err}"),
        }
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            return request;
        }
        request.push_str(&line);
    }
}

fn no_auth(request: &str) {
    let request = request.to_ascii_lowercase();
    assert!(!request.contains("\nauthorization:"));
    assert!(!request.contains("\nproxy-authorization:"));
}

#[test]
fn rejects_invalid_endpoints_without_revealing_inputs() {
    for endpoint in [
        "http://username:private@proxy.invalid",
        "http://@proxy.invalid",
        "http://proxy.invalid/path",
        "http://proxy.invalid/./",
        "http://proxy.invalid/?",
        "http://proxy.invalid/#",
        "http://proxy.invalid:0",
        "http://proxy.invalid:",
        "http://proxy.invalid:65536",
        "http://proxy.invalid:-1",
        "http://proxy.invalid:+1",
        "http://proxy.invalid\\elsewhere",
        "http://./",
        "http://.proxy.invalid",
        "http://proxy!invalid",
        "http://proxy%22invalid",
        "http:///proxy.invalid",
        "http://proxy.invalid\n",
        "proxy.invalid:1080",
        "ftp://proxy.invalid",
        "socks4://proxy.invalid",
    ] {
        for result in [
            ProxyPolicy::manual(endpoint),
            ProxyPolicy::system(Some(endpoint), None, None),
        ] {
            let error = result.unwrap_err();
            assert_eq!(error, Error::ProxyConfiguration);
            assert_eq!(error.to_string(), "invalid proxy configuration");
            assert_eq!(format!("{error:?}"), "ProxyConfiguration");
        }
    }
    for endpoint in [
        "HTTPS://private.proxy.invalid:8443/",
        "http://[::1]",
        "socks://[::1]:443",
        "socks5://bücher.invalid",
        "socks5h://proxy.invalid",
    ] {
        assert_eq!(
            format!("{:?}", ProxyPolicy::manual(endpoint).unwrap()),
            "ProxyPolicy { .. }"
        );
    }
}

#[test]
fn manual_proxy_carries_full_get_head_and_ranges() {
    let proxy = listener();
    let policy = ProxyPolicy::manual(&format!("http://{}", proxy.local_addr().unwrap())).unwrap();
    let server = thread::spawn(move || {
        for (method, range, reply) in [
            ("GET", None, format!("{FULL}abcdef")),
            ("HEAD", None, FULL.to_owned()),
            ("GET", Some("bytes=3-"), PART.to_owned()),
            ("GET", Some("bytes=3-5"), PART.to_owned()),
        ] {
            let mut stream = accept(&proxy);
            let request = read_request(&mut stream);
            assert!(
                request.starts_with(&format!("{method} http://remote.invalid/file HTTP/1.1\r\n"))
            );
            no_auth(&request);
            let headers = request.to_ascii_lowercase();
            assert!(headers.contains("\naccept-encoding: identity\r\n"));
            if let Some(range) = range {
                assert!(headers.contains(&format!("\nrange: {range}\r\n")));
                assert!(headers.contains("\nif-range: \"same\"\r\n"));
            }
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    let url = "http://remote.invalid/file";
    let agent = UserAgent::default();
    let mut body = Vec::new();
    let mut get = get_with_proxy(url, &agent, None, &policy).unwrap();
    assert_eq!(get.filename(), Some("fixture.bin"));
    get.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"abcdef");
    assert_eq!(
        probe_filename_with_proxy(url, &agent, None, &policy)
            .unwrap()
            .as_deref(),
        Some("fixture.bin")
    );
    body.clear();
    get_range_with_proxy(url, 3, "\"same\"", 6, &agent, None, &policy)
        .unwrap()
        .read_to_end(&mut body)
        .unwrap();
    assert_eq!(body, b"def");
    body.clear();
    RangeClient::with_proxy(&agent, None, &policy)
        .unwrap()
        .get_bounded(url, 3, 5, "\"same\"", 6)
        .unwrap()
        .read_to_end(&mut body)
        .unwrap();
    assert_eq!(body, b"def");
    server.join().unwrap();
}

#[test]
fn failed_manual_proxy_never_connects_to_origin() {
    let origin = listener();
    let proxy = listener();
    let policy = ProxyPolicy::manual(&format!("http://{}", proxy.local_addr().unwrap())).unwrap();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut stream = accept(&proxy);
        let request = read_request(&mut stream);
        assert!(request.starts_with("GET http://"));
        no_auth(&request);
        stream
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
    });
    assert_eq!(
        get_with_proxy(&url, &UserAgent::default(), None, &policy).unwrap_err(),
        Error::UnexpectedStatus(502)
    );
    server.join().unwrap();
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    // The previous proxy listener is now closed. A connection failure also
    // cannot silently turn this policy into a direct request.
    assert!(get_with_proxy(&url, &UserAgent::default(), None, &policy).is_err());
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        get_with_proxy(
            &url,
            &UserAgent::default(),
            None,
            &ProxyPolicy::unavailable()
        )
        .unwrap_err(),
        Error::ProxyConfiguration
    );
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn system_bypass_is_explicit_and_supports_literal_ips_and_global_wildcard() {
    for entry in ["127.0.0.1", "127.0.0.0/8", "other.invalid, *"] {
        let origin = listener();
        let proxy = listener();
        let endpoint = format!("http://{}", proxy.local_addr().unwrap());
        let policy = ProxyPolicy::system(Some(&endpoint), Some(&endpoint), Some(entry)).unwrap();
        let url = format!("http://{}/file", origin.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut stream = accept(&origin);
            let request = read_request(&mut stream);
            assert!(request.starts_with("GET /file HTTP/1.1\r\n"));
            stream
                .write_all(format!("{FULL}abcdef").as_bytes())
                .unwrap();
        });
        get_with_proxy(&url, &UserAgent::default(), None, &policy).unwrap();
        server.join().unwrap();
        assert_eq!(
            proxy.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    for entry in [
        "*.invalid",
        "some.invalid:80",
        "127.0.0.1/33",
        "[127.0.0.1]",
    ] {
        assert_eq!(
            ProxyPolicy::system(Some("http://proxy.invalid"), None, Some(entry)).unwrap_err(),
            Error::ProxyConfiguration
        );
    }
}

#[test]
fn https_uses_its_system_proxy_and_proxy_407_is_not_an_origin_challenge() {
    let http = listener();
    let https = listener();
    let http_endpoint = format!("http://{}", http.local_addr().unwrap());
    let https_endpoint = format!("http://{}", https.local_addr().unwrap());
    let policy = ProxyPolicy::system(Some(&http_endpoint), Some(&https_endpoint), None).unwrap();
    let server = thread::spawn(move || {
        let mut stream = accept(&https);
        let request = read_request(&mut stream);
        assert!(request.starts_with("CONNECT remote.invalid:443 HTTP/1.1\r\n"));
        no_auth(&request);
        stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"proxy-fixture\"\r\nWWW-Authenticate: Basic realm=\"origin-fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let error = get_with_proxy(
        "https://remote.invalid/file",
        &UserAgent::default(),
        None,
        &policy,
    )
    .unwrap_err();
    assert!(!matches!(error, Error::BasicAuthenticationRequired(_)));
    assert!(!format!("{error:?}").contains("fixture"));
    server.join().unwrap();
    assert_eq!(
        http.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn socks5_aliases_send_the_hostname_to_the_proxy() {
    for scheme in ["socks", "socks5", "socks5h"] {
        let proxy = listener();
        let policy =
            ProxyPolicy::manual(&format!("{scheme}://{}", proxy.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            let mut stream = accept(&proxy);
            let mut hello = [0; 3];
            stream.read_exact(&mut hello).unwrap();
            assert_eq!(hello, [5, 1, 0]);
            stream.write_all(&[5, 0]).unwrap();
            let mut command = [0; 5];
            stream.read_exact(&mut command).unwrap();
            assert_eq!(&command[..4], &[5, 1, 0, 3]);
            let mut destination = vec![0; usize::from(command[4]) + 2];
            stream.read_exact(&mut destination).unwrap();
            assert_eq!(destination, b"remote.invalid\0P");
            stream
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
                .unwrap();
            let request = read_request(&mut stream);
            assert!(request.starts_with("GET /file HTTP/1.1\r\n"));
            no_auth(&request);
            stream
                .write_all(format!("{FULL}abcdef").as_bytes())
                .unwrap();
        });
        let response = get_with_proxy(
            "http://remote.invalid/file",
            &UserAgent::default(),
            None,
            &policy,
        )
        .unwrap();
        assert_eq!(response.filename(), Some("fixture.bin"));
        server.join().unwrap();
    }
}

#[test]
fn authenticated_proxy_reapplies_basic_across_redirects_and_keeps_it_off_direct_routes() {
    // "p%2F@ss:word" includes a literal percent escape and a Basic delimiter in
    // the password. They must be forwarded as entered, without double decode.
    const BASIC: &str = "Proxy-Authorization: Basic dXNlcjpwJTJGQHNzOndvcmQ=\r\n";
    let secrets = ProxyCredentials::new("user", "p%2F@ss:word").unwrap();
    let proxy = listener();
    let endpoint = format!("http://{}", proxy.local_addr().unwrap());
    let policy = ProxyPolicy::manual_for(&endpoint, true, false, Some(&secrets)).unwrap();
    let server = thread::spawn(move || {
        for (target, reply) in [
            ("one.invalid", "HTTP/1.1 302 Found\r\nLocation: http://two.invalid/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()),
            ("two.invalid", format!("{FULL}abcdef")),
        ] {
            let mut stream = accept(&proxy);
            let request = read_request(&mut stream);
            assert!(request.starts_with(&format!("GET http://{target}/file HTTP/1.1\r\n")));
            assert!(request.lines().any(|line| line.eq_ignore_ascii_case(BASIC.trim_end()) && line.split_once(": ").unwrap().1 == BASIC.trim_end().split_once(": ").unwrap().1));
            assert!(!request.to_ascii_lowercase().contains("\nauthorization:"));
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    let response = get_with_proxy(
        "http://one.invalid/file",
        &UserAgent::default(),
        None,
        &policy,
    )
    .unwrap();
    assert_eq!(response.filename(), Some("fixture.bin"));
    server.join().unwrap();

    let origin = listener();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut stream = accept(&origin);
        let request = read_request(&mut stream);
        assert!(request.starts_with("GET /file HTTP/1.1\r\n"));
        no_auth(&request);
        stream
            .write_all(format!("{FULL}abcdef").as_bytes())
            .unwrap();
    });
    let https_only = ProxyPolicy::manual_for(&endpoint, false, true, Some(&secrets)).unwrap();
    get_with_proxy(&url, &UserAgent::default(), None, &https_only).unwrap();
    server.join().unwrap();
    assert_eq!(format!("{secrets:?}"), "ProxyCredentials([redacted])");
    assert_eq!(format!("{policy:?}"), "ProxyPolicy { .. }");
}

#[test]
fn missing_proxy_credentials_block_selected_get_probe_and_range_before_network() {
    let origin = listener();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    let agent = UserAgent::default();
    let blocked = ProxyPolicy::manual_credentials_required(true, false);
    let expected = Error::MissingProxyCredentials;
    assert_eq!(
        get_with_proxy(&url, &agent, None, &blocked).unwrap_err(),
        expected
    );
    assert_eq!(
        probe_filename_with_proxy(&url, &agent, None, &blocked).unwrap_err(),
        expected
    );
    assert_eq!(
        get_range_with_proxy(&url, 3, "\"same\"", 6, &agent, None, &blocked).unwrap_err(),
        expected
    );
    assert_eq!(
        RangeClient::with_proxy(&agent, None, &blocked)
            .unwrap()
            .get_bounded(&url, 3, 5, "\"same\"", 6)
            .unwrap_err(),
        expected
    );
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    // The initial HTTP request is direct, but the HTTPS redirect is selected
    // and must not be sent when its manual proxy credentials are absent.
    let port = origin.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let mut stream = accept(&origin);
        no_auth(&read_request(&mut stream));
        write!(stream, "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:{port}/file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        origin
    });
    let blocked = ProxyPolicy::manual_credentials_required(false, true);
    assert_eq!(
        get_with_proxy(&url, &agent, None, &blocked).unwrap_err(),
        expected
    );
    assert_eq!(
        server.join().unwrap().accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn rejected_or_missing_proxy_basic_does_not_fall_back() {
    let origin = listener();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    let proxy = listener();
    let endpoint = format!("http://{}", proxy.local_addr().unwrap());
    let server = thread::spawn(move || {
        for has_credentials in [false, true] {
            let mut stream = accept(&proxy);
            let request = read_request(&mut stream).to_ascii_lowercase();
            assert_eq!(
                request.contains("\nproxy-authorization: basic "),
                has_credentials
            );
            assert!(!request.contains("\nauthorization:"));
            stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        }
    });
    let bad = ProxyCredentials::new("fixture", "incorrect").unwrap();
    for credentials in [None, Some(&bad)] {
        let policy = ProxyPolicy::manual_for(&endpoint, true, false, credentials).unwrap();
        assert_eq!(
            get_with_proxy(&url, &UserAgent::default(), None, &policy).unwrap_err(),
            Error::UnexpectedStatus(407)
        );
    }
    server.join().unwrap();
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn socks5_credentials_are_confined_to_negotiation() {
    let proxy = listener();
    let endpoint = format!("socks5://{}", proxy.local_addr().unwrap());
    let secrets = ProxyCredentials::new("fíx%2F", "p%40:ss").unwrap();
    let policy = ProxyPolicy::manual_for(&endpoint, true, false, Some(&secrets)).unwrap();
    let server = thread::spawn(move || {
        let mut stream = accept(&proxy);
        let mut greeting = [0; 2];
        stream.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting[0], 5);
        let mut methods = vec![0; usize::from(greeting[1])];
        stream.read_exact(&mut methods).unwrap();
        assert!(methods.contains(&2));
        stream.write_all(&[5, 2]).unwrap();
        let mut auth = [0; 2];
        stream.read_exact(&mut auth).unwrap();
        assert_eq!(auth[0], 1);
        let mut username = vec![0; usize::from(auth[1])];
        stream.read_exact(&mut username).unwrap();
        assert_eq!(username, "fíx%2F".as_bytes());
        let mut password_len = [0; 1];
        stream.read_exact(&mut password_len).unwrap();
        let mut password = vec![0; usize::from(password_len[0])];
        stream.read_exact(&mut password).unwrap();
        assert_eq!(password, b"p%40:ss");
        stream.write_all(&[1, 0]).unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(&request[..4], &[5, 1, 0, 3]);
        let mut destination = vec![0; usize::from(request[4]) + 2];
        stream.read_exact(&mut destination).unwrap();
        assert_eq!(destination, b"remote.invalid\0P");
        stream
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])
            .unwrap();
        let request = read_request(&mut stream);
        assert!(request.starts_with("GET /file HTTP/1.1\r\n"));
        no_auth(&request);
        stream
            .write_all(format!("{FULL}abcdef").as_bytes())
            .unwrap();
    });
    get_with_proxy(
        "http://remote.invalid/file",
        &UserAgent::default(),
        None,
        &policy,
    )
    .unwrap();
    server.join().unwrap();
}

#[test]
fn rejects_empty_or_ambiguous_proxy_credentials_and_empty_routes() {
    for (username, password) in [
        ("", "test"),
        ("test", ""),
        ("a:b", "test"),
        ("test\r", "test"),
        ("test", "a\nb"),
        ("test", "a\u{0085}b"),
    ] {
        assert_eq!(
            ProxyCredentials::new(username, password).unwrap_err(),
            Error::ProxyConfiguration
        );
    }
    assert_eq!(
        ProxyCredentials::new(&"é".repeat(128), "test").unwrap_err(),
        Error::ProxyConfiguration
    );
    assert_eq!(
        ProxyCredentials::new("test", &"x".repeat(256)).unwrap_err(),
        Error::ProxyConfiguration
    );
    assert_eq!(
        ProxyPolicy::manual_for("http://proxy.invalid", false, false, None).unwrap_err(),
        Error::ProxyConfiguration
    );
}

#[test]
fn split_manual_routes_use_distinct_proxies_and_credentials() {
    let http = listener();
    let https = listener();
    let http_endpoint = format!("http://{}", http.local_addr().unwrap());
    let https_endpoint = format!("http://{}", https.local_addr().unwrap());
    let http_pair = ProxyCredentials::new("http", "first").unwrap();
    let https_pair = ProxyCredentials::new("https", "second").unwrap();
    let policy = ProxyPolicy::manual_routes(
        Some(ManualRoute {
            endpoint: &http_endpoint,
            credentials: Some(&http_pair),
            requires_auth: true,
        }),
        Some(ManualRoute {
            endpoint: &https_endpoint,
            credentials: Some(&https_pair),
            requires_auth: true,
        }),
    )
    .unwrap();
    let http_server = thread::spawn(move || {
        let mut stream = accept(&http);
        let request = read_request(&mut stream);
        assert!(request.starts_with("GET http://origin.invalid/file HTTP/1.1\r\n"));
        assert!(request.contains("Basic aHR0cDpmaXJzdA=="));
        stream
            .write_all(format!("{FULL}abcdef").as_bytes())
            .unwrap();
    });
    let https_server = thread::spawn(move || {
        let mut stream = accept(&https);
        let request = read_request(&mut stream);
        assert!(request.starts_with("CONNECT origin.invalid:443 HTTP/1.1\r\n"));
        assert!(request.contains("Basic aHR0cHM6c2Vjb25k"));
        stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let agent = UserAgent::default();
    get_with_proxy("http://origin.invalid/file", &agent, None, &policy).unwrap();
    let error = get_with_proxy("https://origin.invalid/file", &agent, None, &policy).unwrap_err();
    assert!(!matches!(error, Error::BasicAuthenticationRequired(_)));
    http_server.join().unwrap();
    https_server.join().unwrap();

    let gate = ProxyPolicy::manual_routes(
        Some(ManualRoute {
            endpoint: &http_endpoint,
            credentials: None,
            requires_auth: true,
        }),
        Some(ManualRoute {
            endpoint: &https_endpoint,
            credentials: Some(&https_pair),
            requires_auth: true,
        }),
    )
    .unwrap();
    assert_eq!(
        get_with_proxy("http://origin.invalid/file", &agent, None, &gate).unwrap_err(),
        Error::MissingProxyCredentials
    );
}

#[test]
fn automatic_policy_resolves_sanitized_targets_for_every_request_kind() {
    let origin = listener();
    let proxy = listener();
    let proxy_endpoint = format!("http://{}", proxy.local_addr().unwrap());
    let initial = format!(
        "http://{}/start?secret=hidden#fragment",
        origin.local_addr().unwrap()
    );
    let initial_sanitized = format!("http://{}/", origin.local_addr().unwrap());
    let resolver = ProxyPolicy::automatic(move |target| match target {
        "http://remote.invalid/" => Ok(Some(proxy_endpoint.clone())),
        "https://remote.invalid/" => Err(Error::TimedOut),
        target if target == initial_sanitized => Ok(None),
        _ => Err(Error::ProxyConfiguration),
    });
    let server = thread::spawn(move || {
        let mut stream = accept(&origin);
        assert!(read_request(&mut stream).starts_with("GET /start?secret=hidden HTTP/1.1\r\n"));
        stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://remote.invalid/file?token=secret#hidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let proxy_server = thread::spawn(move || {
        for (request_prefix, response) in [
            ("GET ", format!("{FULL}abcdef")),
            ("HEAD ", FULL.to_owned()),
            ("GET ", PART.to_owned()),
        ] {
            let mut stream = accept(&proxy);
            let request = read_request(&mut stream);
            assert!(request.starts_with(&format!(
                "{request_prefix}http://remote.invalid/file?token=secret HTTP/1.1\r\n"
            )));
            no_auth(&request);
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let agent = UserAgent::default();
    let file = "http://remote.invalid/file?token=secret#hidden";
    get_with_proxy(&initial, &agent, None, &resolver).unwrap();
    assert_eq!(
        probe_filename_with_proxy(file, &agent, None, &resolver)
            .unwrap()
            .as_deref(),
        Some("fixture.bin")
    );
    assert_eq!(
        RangeClient::with_proxy(&agent, None, &resolver)
            .unwrap()
            .get_bounded(file, 3, 5, "\"same\"", 6)
            .unwrap()
            .total(),
        Some(3)
    );
    assert_eq!(
        get_with_proxy(
            "https://remote.invalid/private?secret=hidden#token",
            &agent,
            None,
            &resolver
        )
        .unwrap_err(),
        Error::TimedOut
    );
    server.join().unwrap();
    proxy_server.join().unwrap();
}

#[test]
fn automatic_error_or_invalid_endpoint_never_goes_direct() {
    let origin = listener();
    let url = format!("http://{}/file", origin.local_addr().unwrap());
    let agent = UserAgent::default();
    let unexpected = ProxyPolicy::automatic(|_| Err(Error::ProxyConfiguration));
    let invalid = ProxyPolicy::automatic(|_| Ok(Some("http://user:secret@proxy.invalid".into())));
    for proxy in [unexpected, invalid] {
        assert_eq!(
            get_with_proxy(&url, &agent, None, &proxy).unwrap_err(),
            Error::ProxyConfiguration
        );
    }
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
