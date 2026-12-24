use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
};

// The origin owns the disposable CA, key and certificate. Closing stdin stops
// it and removes its temporary directory, even if an assertion unwinds.
const ORIGIN: &str = r#"
import base64, http.server, os, select, socket, ssl, subprocess, sys, tempfile, threading
from pathlib import Path

def openssl(*args):
    subprocess.run(["openssl", *args], stdout=subprocess.DEVNULL,
                   stderr=subprocess.PIPE, check=True, timeout=15)

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.serve_file(True)
    def do_HEAD(self):
        self.serve_file(False)
    def serve_file(self, write_body):
        assert self.headers.get("Proxy-Authorization") is None
        authorization = self.headers.get("Authorization")
        fixture_auth = "Basic " + base64.b64encode(b"fixture:local").decode("ascii")
        if self.path == "/initial":
            assert authorization is None
            self.send_response(302)
            self.send_header("Location", "/books/file")
            self.end_headers()
            return
        if self.path in ("/status/403", "/status/407"):
            assert authorization is None
            status = int(self.path.rsplit("/", 1)[1])
            self.send_response(status)
            if status == 407:
                self.send_header("Proxy-Authenticate", 'Basic realm="Loopback"')
            self.end_headers()
            return
        if self.path == "/outside/public":
            assert authorization is None
        elif self.path != "/fixture":
            realm = "Other" if self.path == "/books/other-realm" else "Biblioteca · Edición"
            bearer = self.path == "/books/bearer"
            if not self.path.startswith("/books/") or realm == "Other" or bearer:
                assert authorization is None
            if authorization != fixture_auth:
                self.send_response(401)
                challenge = f'Bearer realm="{realm}"' if bearer else f'Basic realm="{realm}"'
                # The handler emits Latin-1 header bytes; pass the intended UTF-8 octets.
                self.send_header("WWW-Authenticate", challenge.encode("utf-8").decode("latin-1"))
                self.end_headers()
                return
            if self.path in ("/books/redirect", "/books/cross-origin"):
                target = "/outside/public"
                if self.path == "/books/cross-origin":
                    target = f"https://localhost:{self.server.sibling_port}{target}"
                self.send_response(302)
                self.send_header("Location", target)
                self.end_headers()
                return
        body = b"verified HTTPS bytes"
        if self.headers.get("Range") == "bytes=1-3":
            assert self.headers.get("If-Range") == '"fixture-v1"'
            self.send_response(206)
            bounds = "0-2" if self.path == "/books/invalid-range" else "1-3"
            self.send_header("Content-Range", f"bytes {bounds}/{len(body)}")
            body = body[1:4]
        else:
            self.send_response(200)
        if self.path == "/books/invalid-framing":
            self.send_header("Content-Range", f"bytes 0-0/{len(body)}")
        self.send_header("ETag", '"fixture-v1"')
        self.send_header("Content-Disposition", "attachment; filename=book.txt")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if write_body:
            self.wfile.write(body)
    def log_message(self, *args):
        pass

class ConnectProxy(http.server.BaseHTTPRequestHandler):
    def do_CONNECT(self):
        # This fixture only tunnels to its one known local TLS origin.
        port = self.server.origin_port
        assert self.path in (f"localhost:{port}", f"127.0.0.1:{port}")
        assert self.headers.get("Authorization") is None
        proxy_auth = "Basic " + base64.b64encode(b"proxy:separate").decode("ascii")
        if self.headers.get("Proxy-Authorization") != proxy_auth:
            self.send_response(407)
            self.send_header("Proxy-Authenticate", 'Basic realm="Proxy test"')
            self.end_headers()
            return
        with socket.create_connection(("127.0.0.1", port), timeout=3) as origin:
            self.send_response(200)
            self.end_headers()
            client = self.connection
            client.settimeout(3)
            while True:
                ready, _, _ = select.select([client, origin], [], [], 3)
                if not ready:
                    return
                for reader in ready:
                    data = reader.recv(65536)
                    if not data:
                        return
                    writer = origin if reader is client else client
                    writer.sendall(data)
    def log_message(self, *args):
        pass

with tempfile.TemporaryDirectory(prefix="radiance-tls-") as directory:
    os.chdir(directory)
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=Radiance test CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign", "-keyout", "ca.key", "-out", "ca.pem")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
            "-keyout", "origin.key", "-out", "origin.csr")
    Path("leaf.ext").write_text("basicConstraints=critical,CA:FALSE\n"
        "subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n")
    openssl("x509", "-req", "-in", "origin.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
            "-CAcreateserial", "-days", "1", "-extfile", "leaf.ext", "-out", "origin.pem")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("origin.pem", "origin.key")
    with (http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
          http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as sibling,
          http.server.ThreadingHTTPServer(("127.0.0.1", 0), ConnectProxy) as proxy):
        server.sibling_port = sibling.server_port
        sibling.sibling_port = server.server_port
        threads = []
        for origin in (server, sibling):
            origin.socket = context.wrap_socket(origin.socket, server_side=True)
            thread = threading.Thread(target=origin.serve_forever, daemon=True)
            thread.start()
            threads.append(thread)
        proxy.origin_port = server.server_port
        proxy_thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        proxy_thread.start()
        print(server.server_port, flush=True)
        print(Path("ca.pem").resolve(), flush=True)
        print(proxy.server_port, flush=True)
        sys.stdin.read()
        proxy.shutdown()
        proxy_thread.join()
        server.shutdown()
        sibling.shutdown()
        for thread in threads:
            thread.join()
"#;

struct Origin(Child);

impl Drop for Origin {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn get_using(
    url: Url,
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<Response, Error> {
    let mut builder = Some(builder);
    super::get_using(
        url,
        || builder.take().unwrap(),
        credentials,
        &ProxyPolicy::default(),
        None,
    )
}

fn probe_using(
    url: Url,
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<Option<String>, Error> {
    let mut builder = Some(builder);
    super::probe_using(
        url,
        || builder.take().unwrap(),
        credentials,
        &ProxyPolicy::default(),
    )
}

fn range_client_using(
    builder: ClientBuilder,
    credentials: Option<&SiteCredentials>,
) -> Result<RangeClient, Error> {
    Ok(RangeClient {
        transport: RangeTransport::Reusable(build_range_client(builder)?),
        credentials: credentials.cloned(),
        proxy: ProxyPolicy::default(),
        browser: None,
    })
}

#[test]
#[ignore = "requires python3, openssl and a loopback socket"]
fn verifies_tls_trust_and_hostname_for_a_complete_transfer() {
    let mut origin = Origin(
        Command::new("python3")
            .args(["-I", "-c", ORIGIN])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut output = BufReader::new(origin.0.stdout.take().unwrap()).lines();
    let port = output.next().expect("origin did not start").unwrap();
    let port: u16 = port.parse().unwrap();
    let ca_file = output.next().expect("missing fixture CA").unwrap();
    let proxy_port = output.next().expect("proxy did not start").unwrap();
    let endpoint = format!("http://127.0.0.1:{proxy_port}");
    let pair = crate::ProxyCredentials::new("proxy", "separate").unwrap();
    let proxy = ProxyPolicy::manual_for(&endpoint, false, true, Some(&pair)).unwrap();
    let cert = reqwest::Certificate::from_pem(&std::fs::read(ca_file).unwrap()).unwrap();
    let trusted = || {
        client_builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(cert.clone())
    };
    let url = format!("https://localhost:{port}/fixture");
    assert_eq!(get(&url).unwrap_err(), Error::RequestFailed);

    let wrong_host = format!("https://127.0.0.1:{port}/fixture");
    assert_eq!(
        get_using(parse_url(&wrong_host).unwrap(), trusted(), None).unwrap_err(),
        Error::RequestFailed
    );
    let mut response = get_using(parse_url(&url).unwrap(), trusted(), None).unwrap();
    let mut body = Vec::new();
    response.read_to_end(&mut body).unwrap();
    assert_eq!(response.total(), Some(body.len() as u64));
    assert_eq!(body, b"verified HTTPS bytes");

    let url = |path: &str| parse_url(&format!("https://localhost:{port}{path}")).unwrap();
    let error = get_using(url("/books/file"), trusted(), None).unwrap_err();
    let Error::BasicAuthenticationRequired(challenge) = error else {
        panic!("expected typed Basic challenge: {error:?}");
    };
    assert_eq!(challenge.origin(), format!("https://localhost:{port}"));
    assert_eq!(challenge.directory(), "/books/");
    assert_eq!(challenge.realm(), "Biblioteca · Edición");
    let credentials =
        SiteCredentials::new(challenge.clone(), "fixture".into(), "local".into()).unwrap();

    let attempt = credentials.for_attempt();
    let _ = get_using(url("/fixture"), trusted(), Some(&attempt)).unwrap();
    assert!(attempt.has_download_access());
    assert!(
        !attempt.was_accepted(),
        "a public response does not verify the candidate"
    );
    let response = get_using(url("/books/file"), trusted(), Some(&attempt)).unwrap();
    assert!(attempt.was_accepted());
    assert!(!credentials.has_download_access());
    assert!(!attempt.for_attempt().has_download_access());

    assert_eq!(response.filename(), Some("book.txt"));
    assert_eq!(response.strong_etag(), Some("\"fixture-v1\""));
    let response = get_using(url("/initial"), trusted(), Some(&credentials)).unwrap();
    assert!(
        response.strong_etag().is_none(),
        "a redirected representation is not resumable"
    );
    assert_eq!(
        probe_using(url("/books/file"), trusted(), Some(&credentials))
            .unwrap()
            .as_deref(),
        Some("book.txt")
    );

    let attempt = credentials.for_attempt();
    let _ = probe_using(url("/books/file"), trusted(), Some(&attempt)).unwrap();
    assert!(!attempt.has_download_access());
    assert!(
        !attempt.was_accepted(),
        "HEAD alone does not verify the candidate"
    );
    let ranges = range_client_using(trusted(), Some(&attempt)).unwrap();
    let mut range = ranges
        .get_bounded(
            url("/books/file").as_str(),
            1,
            3,
            "\"fixture-v1\"",
            body.len() as u64,
        )
        .unwrap();
    let mut bytes = Vec::new();
    range.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"eri");
    assert!(attempt.has_download_access());
    assert!(
        attempt.was_accepted(),
        "the range worker shares the attempt tracker"
    );

    for path in ["/outside/file", "/books/other-realm"] {
        assert!(matches!(
            get_using(url(path), trusted(), Some(&credentials)),
            Err(Error::BasicAuthenticationRequired(_))
        ));
    }
    assert_eq!(
        get_using(url("/books/bearer"), trusted(), Some(&credentials)).unwrap_err(),
        Error::UnexpectedStatus(401)
    );
    for path in ["/books/redirect", "/books/cross-origin"] {
        let attempt = credentials.for_attempt();
        let mut response = get_using(url(path), trusted(), Some(&attempt)).unwrap();
        assert!(response.strong_etag().is_none());
        let mut bytes = Vec::new();
        response.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, body);
        assert!(attempt.has_download_access());
        assert!(
            !attempt.was_accepted(),
            "anonymous redirect response cannot verify credentials"
        );
    }
    let retry = credentials.for_attempt();
    for (path, expected) in [
        ("/status/403", Error::UnexpectedStatus(403)),
        ("/status/407", Error::UnexpectedStatus(407)),
        ("/books/invalid-framing", Error::InvalidFraming),
    ] {
        assert_eq!(
            get_using(url(path), trusted(), Some(&retry)).unwrap_err(),
            expected
        );
        assert!(!retry.has_download_access());
    }
    let ranges = range_client_using(trusted(), Some(&retry)).unwrap();
    assert!(
        ranges
            .get_bounded(
                url("/books/invalid-range").as_str(),
                1,
                3,
                "\"fixture-v1\"",
                body.len() as u64,
            )
            .is_err()
    );
    assert!(!retry.has_download_access());
    let rejected =
        SiteCredentials::new(challenge, "fixture".into(), "not the test password".into()).unwrap();
    let rejected = rejected.for_attempt();
    assert!(matches!(
        get_using(url("/books/file"), trusted(), Some(&rejected)),
        Err(Error::BasicAuthenticationRequired(_))
    ));
    assert!(!rejected.has_download_access());

    // Even through an HTTP CONNECT proxy, TLS still authenticates the
    // origin; a connected tunnel does not mean its certificate is trusted.
    assert_eq!(
        get_with_proxy(
            url("/fixture").as_str(),
            &UserAgent::default(),
            None,
            &proxy
        )
        .unwrap_err(),
        Error::RequestFailed
    );
    assert_eq!(
        get_using(
            parse_url(&wrong_host).unwrap(),
            proxy.apply(trusted()).unwrap(),
            None,
        )
        .unwrap_err(),
        Error::RequestFailed
    );
    for rejected_proxy in [
        ProxyPolicy::manual_for(&endpoint, false, true, None).unwrap(),
        ProxyPolicy::manual_for(
            &endpoint,
            false,
            true,
            Some(&crate::ProxyCredentials::new("proxy", "wrong").unwrap()),
        )
        .unwrap(),
    ] {
        let attempt = credentials.for_attempt();
        let error = get_using(
            url("/books/file"),
            rejected_proxy.apply(trusted()).unwrap(),
            Some(&attempt),
        )
        .unwrap_err();
        assert!(!matches!(error, Error::BasicAuthenticationRequired(_)));
        assert!(!attempt.has_download_access());
    }
    let proxied = credentials.for_attempt();
    let mut response = get_using(
        url("/books/file"),
        proxy.apply(trusted()).unwrap(),
        Some(&proxied),
    )
    .unwrap();
    let mut bytes = Vec::new();
    response.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, body);
    assert!(proxied.was_accepted());
}
