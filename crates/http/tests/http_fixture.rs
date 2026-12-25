use radiance_http::{Error, RangeClient, get, get_range};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    thread,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(2);

fn origin(reply: &'static [u8]) -> (String, thread::JoinHandle<()>) {
    origin_with_expected(reply, &[])
}

fn origin_with_expected(
    reply: &'static [u8],
    expected_headers: &'static [&'static str],
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || serve(&listener, reply, expected_headers));
    (format!("http://{addr}/fixture"), server)
}

fn serve(listener: &TcpListener, reply: &[u8], expected_headers: &[&str]) {
    serve_method(listener, reply, expected_headers, "GET");
}

fn serve_method(listener: &TcpListener, reply: &[u8], expected_headers: &[&str], method: &str) {
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    let mut request = BufReader::new(&mut stream);
    let mut line = String::new();
    request.read_line(&mut line).unwrap();
    assert_eq!(line, format!("{method} /fixture HTTP/1.1\r\n"));
    let mut headers = Vec::new();
    for _ in 0..32 {
        line.clear();
        assert_ne!(request.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        headers.push(line.trim_end().to_owned());
    }
    assert!(
        headers
            .iter()
            .any(|line| line.eq_ignore_ascii_case("accept-encoding: identity"))
    );
    for expected in expected_headers {
        let (field, value) = expected.split_once(':').unwrap();
        assert!(
            headers.iter().any(|line| line
                .split_once(':')
                .is_some_and(|(name, got)| field.eq_ignore_ascii_case(name) && value == got)),
            "{expected}"
        );
    }
    stream.write_all(reply).unwrap();
}

#[test]
fn downloads_a_fixed_length_identity_body() {
    let (url, server) =
        origin(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nradiance");
    let mut response = get(&url).unwrap();
    assert_eq!(response.total(), Some(8));
    assert_eq!(response.framed_length(), Some(8));
    let mut bytes = Vec::new();
    response.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"radiance");
    server.join().unwrap();
}

#[test]
fn sends_the_default_or_custom_user_agent_and_rejects_invalid_values() {
    use radiance_http::{MAX_USER_AGENT_BYTES, UserAgent, get_with_user_agent};

    let (url, server) = origin_with_expected(
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        &[concat!(
            "user-agent: Radiance/",
            env!("RADIANCE_EMBEDDED_VERSION")
        )],
    );
    get(&url).unwrap();
    server.join().unwrap();

    let (url, server) = origin_with_expected(
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        &["user-agent: Radiance Fixture/2.0"],
    );
    get_with_user_agent(&url, &UserAgent::parse(" Radiance Fixture/2.0 ").unwrap()).unwrap();
    server.join().unwrap();

    assert_eq!(UserAgent::parse(" "), Some(UserAgent::default()));
    assert!(UserAgent::parse("test\r\nX-Test: injected").is_none());
    assert!(UserAgent::parse("unicode é").is_none());
    assert!(UserAgent::parse(&"x".repeat(MAX_USER_AGENT_BYTES)).is_some());
    assert!(UserAgent::parse(&"x".repeat(MAX_USER_AGENT_BYTES + 1)).is_none());
}

#[test]
fn distinguishes_chunked_unknown_size_and_empty_files() {
    let (url, server) = origin(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
    );
    let mut response = get(&url).unwrap();
    assert_eq!(response.total(), None);
    let mut body = Vec::new();
    response.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"abc");
    server.join().unwrap();

    let (url, server) =
        origin(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let mut response = get(&url).unwrap();
    assert_eq!(response.total(), Some(0));
    body.clear();
    assert_eq!(response.read_to_end(&mut body).unwrap(), 0);
    server.join().unwrap();
}

#[test]
fn truncation_is_a_body_error() {
    let (url, server) =
        origin(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nrad");
    let mut response = get(&url).unwrap();
    let mut body = Vec::new();
    let error = response.read_to_end(&mut body).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    assert_eq!(error.to_string(), "HTTP response body read failed");
    assert_eq!(body, b"rad");
    server.join().unwrap();
}

#[test]
fn rejects_partial_responses_and_non_identity_encoding() {
    let (url, server) = origin(
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/2\r\nContent-Length: 2\r\nConnection: close\r\n\r\nab",
    );
    assert_eq!(get(&url).unwrap_err(), Error::UnexpectedStatus(206));
    server.join().unwrap();

    let (url, server) = origin(
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\nConnection: close\r\n\r\nab",
    );
    assert_eq!(get(&url).unwrap_err(), Error::UnsupportedEncoding);
    server.join().unwrap();
}

#[test]
fn disallows_credentials_and_non_http_urls() {
    for url in [
        "http://alice:private@127.0.0.1/fixture",
        "file:///etc/passwd",
        "http://",
    ] {
        let error = get(url).unwrap_err();
        assert_eq!(error, Error::InvalidUrl);
        assert!(!error.to_string().contains("private"));
    }
}

const RANGE_REQUEST: &[&str] = &["range: bytes=3-", "if-range: \"one\""];

#[test]
fn resumes_only_the_exact_remaining_identity_bytes() {
    let (url, server) = origin_with_expected(
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nContent-Length: 5\r\nConnection: close\r\n\r\niance",
        RANGE_REQUEST,
    );
    let mut response = get_range(&url, 3, "\"one\"", 8).unwrap();
    assert_eq!(response.total(), Some(5));
    assert_eq!(response.strong_etag(), Some("\"one\""));
    let mut body = Vec::new();
    response.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"iance");
    server.join().unwrap();
}

#[test]
fn rejects_full_unsatisfiable_and_redirect_responses_to_a_range() {
    for (reply, status) in [
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"[..], 200),
        (&b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */8\r\nContent-Length: 0\r\n\r\n"[..], 416),
        (&b"HTTP/1.1 302 Found\r\nLocation: /fixture\r\nContent-Length: 0\r\n\r\n"[..], 302),
    ] {
        let (url, server) = origin_with_expected(reply, RANGE_REQUEST);
        assert_eq!(get_range(&url, 3, "\"one\"", 8).unwrap_err(), Error::UnexpectedStatus(status));
        server.join().unwrap();
    }
}

#[test]
fn refuses_to_append_inconsistent_ranges_or_validators() {
    for (reply, expected) in [
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-7/8\r\nETag: \"one\"\r\nContent-Length: 6\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-6/8\r\nETag: \"one\"\r\nContent-Length: 4\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-8/9\r\nETag: \"one\"\r\nContent-Length: 6\r\n\r\n"[..], Error::RepresentationChanged),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Length: 5\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: W/\"one\"\r\nContent-Length: 5\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"two\"\r\nContent-Length: 5\r\n\r\n"[..], Error::RepresentationChanged),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nETag: \"one\"\r\nContent-Length: 5\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nContent-Length: 5\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nContent-Length: 4\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nContent-Encoding: gzip\r\nContent-Length: 5\r\n\r\n"[..], Error::UnsupportedEncoding),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nContent-Type: multipart/byteranges; boundary=test\r\nContent-Length: 5\r\n\r\n"[..], Error::InvalidFraming),
    ] {
        let (url, server) = origin_with_expected(reply, RANGE_REQUEST);
        assert_eq!(get_range(&url, 3, "\"one\"", 8).unwrap_err(), expected);
        server.join().unwrap();
    }
}

#[test]
fn limits_consumable_bytes_when_chunked_range_lengths_differ() {
    for (reply, expected, received) in [
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n6\r\n iance\r\n0\r\n\r\n"[..], std::io::ErrorKind::InvalidData, 5),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-7/8\r\nETag: \"one\"\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nianc\r\n0\r\n\r\n"[..], std::io::ErrorKind::UnexpectedEof, 4),
    ] {
        let (url, server) = origin_with_expected(reply, RANGE_REQUEST);
        let mut response = get_range(&url, 3, "\"one\"", 8).unwrap();
        let mut body = Vec::new();
        assert_eq!(response.read_to_end(&mut body).unwrap_err().kind(), expected);
        assert_eq!(body.len(), received);
        assert_eq!(response.total(), Some(5));
        assert_eq!(response.framed_length(), None);
        if expected == std::io::ErrorKind::InvalidData {
            assert!(response.take_discarded_overrun());
            assert_eq!(response.read(&mut [0]).unwrap_err().kind(), expected);
        }
        assert!(!response.take_discarded_overrun());
        server.join().unwrap();
    }
}

#[test]
fn full_get_exposes_only_a_single_valid_strong_validator_without_redirects() {
    for (reply, expected) in [
        (
            &b"HTTP/1.1 200 OK\r\nETag: \"one\"\r\nContent-Length: 0\r\n\r\n"[..],
            Some("\"one\""),
        ),
        (
            &b"HTTP/1.1 200 OK\r\nETag: W/\"one\"\r\nContent-Length: 0\r\n\r\n"[..],
            None,
        ),
        (
            &b"HTTP/1.1 200 OK\r\nETag: \"one\", \"two\"\r\nContent-Length: 0\r\n\r\n"[..],
            None,
        ),
        (
            &b"HTTP/1.1 200 OK\r\nETag: \"one\"\r\nETag: \"one\"\r\nContent-Length: 0\r\n\r\n"[..],
            None,
        ),
    ] {
        let (url, server) = origin(reply);
        assert_eq!(get(&url).unwrap().strong_etag(), expected);
        server.join().unwrap();
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        serve(&listener, b"HTTP/1.1 302 Found\r\nLocation: /fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", &[]);
        serve(
            &listener,
            b"HTTP/1.1 200 OK\r\nETag: \"one\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            &[],
        );
    });
    assert_eq!(get(&url).unwrap().strong_etag(), None);
    server.join().unwrap();
}

const BOUNDED_REQUEST: &[&str] = &["range: bytes=2-4", "if-range: \"one\""];

#[test]
fn retrieves_only_the_requested_bounded_span() {
    let (url, server) = origin_with_expected(
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/8\r\nETag: \"one\"\r\nContent-Length: 3\r\n\r\ndia",
        BOUNDED_REQUEST,
    );
    let client = RangeClient::new().unwrap();
    let mut response = client.get_bounded(&url, 2, 4, "\"one\"", 8).unwrap();
    assert_eq!(response.total(), Some(3));
    let mut body = Vec::new();
    response.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"dia");
    server.join().unwrap();
}

#[test]
fn bounded_ranges_reject_wrong_spans_entities_and_throttling() {
    let client = RangeClient::new().unwrap();
    for (reply, error) in [
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-7/8\r\nETag: \"one\"\r\nContent-Length: 6\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-3/8\r\nETag: \"one\"\r\nContent-Length: 3\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/9\r\nETag: \"one\"\r\nContent-Length: 3\r\n\r\n"[..], Error::RepresentationChanged),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/8\r\nETag: \"two\"\r\nContent-Length: 3\r\n\r\n"[..], Error::RepresentationChanged),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/8\r\nETag: \"one\"\r\nContent-Length: 2\r\n\r\n"[..], Error::InvalidFraming),
        (&b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n"[..], Error::RetryLater(429)),
        (&b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 60\r\nContent-Length: 0\r\n\r\n"[..], Error::RetryLater(503)),
    ] {
        let (url, server) = origin_with_expected(reply, BOUNDED_REQUEST);
        assert_eq!(
            client.get_bounded(&url, 2, 4, "\"one\"", 8).unwrap_err(),
            error
        );
        server.join().unwrap();
    }
}

#[test]
fn bounded_range_stream_detects_short_and_long_bodies() {
    let client = RangeClient::new().unwrap();
    for (reply, expected, received) in [
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/8\r\nETag: \"one\"\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ndian\r\n0\r\n\r\n"[..], std::io::ErrorKind::InvalidData, 3),
        (&b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/8\r\nETag: \"one\"\r\nTransfer-Encoding: chunked\r\n\r\n2\r\ndi\r\n0\r\n\r\n"[..], std::io::ErrorKind::UnexpectedEof, 2),
    ] {
        let (url, server) = origin_with_expected(reply, BOUNDED_REQUEST);
        let mut response = client.get_bounded(&url, 2, 4, "\"one\"", 8).unwrap();
        let mut body = Vec::new();
        assert_eq!(response.read_to_end(&mut body).unwrap_err().kind(), expected);
        assert_eq!(body.len(), received);
        server.join().unwrap();
    }
}

#[test]
fn rejects_invalid_bounded_arguments_without_making_a_request() {
    let client = RangeClient::new().unwrap();
    for (start, end, total, tag) in [
        (0, 0, 0, "\"one\""),
        (3, 2, 8, "\"one\""),
        (3, 8, 8, "\"one\""),
        (2, 4, 8, "W/\"one\""),
    ] {
        assert_eq!(
            client
                .get_bounded("http://127.0.0.1:1/fixture", start, end, tag, total)
                .unwrap_err(),
            Error::InvalidFraming
        );
    }
    assert_eq!(
        client
            .get_bounded("http://alice:pass@127.0.0.1:1/fixture", 2, 4, "\"one\"", 8)
            .unwrap_err(),
        Error::InvalidUrl
    );
}

#[test]
fn reads_optional_modification_date_from_full_and_validated_range_responses() {
    use std::time::UNIX_EPOCH;

    let modified = Some(UNIX_EPOCH + Duration::from_secs(784_111_777));
    let (url, server) = origin(
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n\r\n",
    );
    assert_eq!(get(&url).unwrap().last_modified(), modified);
    server.join().unwrap();

    let (url, server) = origin(
        b"HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nContent-Range: bytes 1-1/2\r\nETag: \"stable\"\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n\r\nx",
    );
    assert_eq!(
        get_range(&url, 1, "\"stable\"", 2).unwrap().last_modified(),
        modified
    );
    server.join().unwrap();

    let (url, server) = origin(
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nLast-Modified: Sun Nov  6 08:49:37 1994\r\n\r\n",
    );
    assert_eq!(get(&url).unwrap().last_modified(), modified);
    server.join().unwrap();

    for reply in [
        &b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nLast-Modified: Sun, 31 Feb 1994 08:49:37 GMT\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\nLast-Modified: Sun, 06 Nov 1994 08:49:37 GMT\r\n\r\n",
    ] {
        let (url, server) = origin(reply);
        assert_eq!(get(&url).unwrap().last_modified(), None);
        server.join().unwrap();
    }
}

#[test]
fn filename_probe_requests_headers_only_and_uses_the_server_hint() {
    use radiance_http::{UserAgent, probe_filename};

    for (reply, expected) in [
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 800\r\nContent-Disposition: attachment; filename=legacy.zip; filename*=UTF-8''edici%C3%B3n.zip\r\n\r\n"[..], Ok(Some("edición.zip"))),
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 800\r\nContent-Disposition: attachment; filename*=UTF-8''broken%ZZ.zip\r\n\r\n"[..], Ok(None)),
        (&b"HTTP/1.1 200 OK\r\nContent-Length: 800\r\n\r\n"[..], Ok(None)),
        (&b"HTTP/1.1 405 Method Not Allowed\r\nContent-Disposition: attachment; filename=not-a-file.zip\r\n\r\n"[..], Err(())),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            serve_method(&listener, reply, &["user-agent: TestProbe/1"], "HEAD");
            // Hold the listener open while the client processes the response.
            // No second request is needed, even if HEAD is unsupported.
            listener.set_nonblocking(true).unwrap();
            listener
        });
        let result = probe_filename(
            &format!("http://{addr}/fixture"),
            &UserAgent::parse("TestProbe/1").unwrap(),
        );
        assert_eq!(result.as_ref().map(|name| name.as_deref()).map_err(|_| ()), expected);
        assert!(matches!(
            server.join().unwrap().accept(),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
        ));
    }
}

#[test]
fn filename_probe_keeps_head_and_uses_only_the_final_origin_hint() {
    use radiance_http::{UserAgent, probe_filename};

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let headers = &["user-agent: TestProbe/1", "accept-encoding: identity"];
        serve_method(
            &listener,
            b"HTTP/1.1 303 See Other\r\nLocation: /fixture\r\nContent-Disposition: attachment; filename=intermediate.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            headers,
            "HEAD",
        );
        serve_method(
            &listener,
            b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=final.zip\r\nContent-Length: 800\r\nConnection: close\r\n\r\n",
            headers,
            "HEAD",
        );
    });
    let agent = UserAgent::parse("TestProbe/1").unwrap();
    assert_eq!(
        probe_filename(&url, &agent).unwrap().as_deref(),
        Some("final.zip")
    );
    server.join().unwrap();
}

#[test]
fn plain_http_basic_and_non_origin_auth_statuses_do_not_request_site_credentials() {
    for (reply, status) in [
        (&b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=Library\r\nContent-Length: 0\r\n\r\n"[..], 401),
        (&b"HTTP/1.1 403 Forbidden\r\nWWW-Authenticate: Basic realm=Library\r\nContent-Length: 0\r\n\r\n"[..], 403),
        (&b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=Library\r\nContent-Length: 0\r\n\r\n"[..], 407),
    ] {
        let (url, server) = origin(reply);
        assert_eq!(get(&url).unwrap_err(), Error::UnexpectedStatus(status));
        server.join().unwrap();
    }
}

#[test]
fn browser_headers_apply_to_full_and_range_requests_but_not_redirects() {
    use radiance_http::{
        BrowserRequestContext, ProxyPolicy, UserAgent, get_range_with_browser_context,
        get_with_browser_context,
    };
    let expected = &[
        "cookie: sid=synthetic",
        "referer: http://example.test/page",
        "user-agent: SyntheticBrowser/1",
    ];
    let context = |url: &str| {
        BrowserRequestContext::new(
            url,
            Some("SyntheticBrowser/1"),
            Some("http://example.test/page"),
            Some("sid=synthetic"),
        )
        .unwrap()
    };
    let (url, server) = origin_with_expected(
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        expected,
    );
    let mut response = get_with_browser_context(
        &url,
        &UserAgent::default(),
        None,
        &ProxyPolicy::default(),
        Some(&context(&url)),
    )
    .unwrap();
    let mut bytes = Vec::new();
    response.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"hello");
    server.join().unwrap();
    let (url, server) = origin_with_expected(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 2-4/5\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nllo", expected);
    let mut response = get_range_with_browser_context(
        &url,
        2,
        "\"v1\"",
        5,
        &UserAgent::default(),
        None,
        &ProxyPolicy::default(),
        Some(&context(&url)),
    )
    .unwrap();
    let mut bytes = Vec::new();
    response.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"llo");
    server.join().unwrap();

    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = target.local_addr().unwrap();
    let redirect = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/fixture", redirect.local_addr().unwrap());
    let server = thread::spawn(move || {
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{address}/fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        serve(&redirect, reply.as_bytes(), expected);
        let (mut socket, _) = target.accept().unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut request = BufReader::new(&mut socket);
        let mut text = String::new();
        loop {
            let mut line = String::new();
            assert!(request.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            text.push_str(&line);
        }
        let text = text.to_ascii_lowercase();
        assert!(!text.contains("cookie:"));
        assert!(!text.contains("referer:"));
        assert!(!text.contains("syntheticbrowser"));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    get_with_browser_context(
        &url,
        &UserAgent::default(),
        None,
        &ProxyPolicy::default(),
        Some(&context(&url)),
    )
    .unwrap();
    server.join().unwrap();
}

#[test]
fn single_attempt_uses_the_first_response_and_never_follows_redirects() {
    use radiance_http::{ProxyPolicy, UserAgent, get_once};

    let (url, server) = origin(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nETag: \"fresh\"\r\nContent-Disposition: attachment; filename=one.bin\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
    );
    let mut response = get_once(&url, &UserAgent::default(), &ProxyPolicy::default()).unwrap();
    assert_eq!(response.filename(), Some("one.bin"));
    assert_eq!(response.total(), None);
    assert_eq!(response.strong_etag(), None);
    let mut data = Vec::new();
    response.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"abc");
    server.join().unwrap();

    let (url, server) = origin(
        b"HTTP/1.1 302 Found\r\nLocation: /fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(
        get_once(&url, &UserAgent::default(), &ProxyPolicy::default()).unwrap_err(),
        Error::UnexpectedStatus(302)
    );
    server.join().unwrap();
}
