use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
};

// The origin owns the disposable CA, key and certificate. Closing stdin stops
// it and removes its temporary directory, even if an assertion unwinds.
const ORIGIN: &str = r#"
import http.server, os, ssl, subprocess, sys, tempfile, threading
from pathlib import Path

def openssl(*args):
    subprocess.run(["openssl", *args], stdout=subprocess.DEVNULL,
                   stderr=subprocess.PIPE, check=True, timeout=15)

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"verified HTTPS bytes"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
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
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        print(server.server_port, flush=True)
        print(Path("ca.pem").resolve(), flush=True)
        sys.stdin.read()
        server.shutdown()
        thread.join()
"#;

struct Origin(Child);

impl Drop for Origin {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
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
        get_using(parse_url(&wrong_host).unwrap(), trusted()).unwrap_err(),
        Error::RequestFailed
    );
    let mut response = get_using(parse_url(&url).unwrap(), trusted()).unwrap();
    let mut body = Vec::new();
    response.read_to_end(&mut body).unwrap();
    assert_eq!(response.total(), Some(body.len() as u64));
    assert_eq!(body, b"verified HTTPS bytes");
}
