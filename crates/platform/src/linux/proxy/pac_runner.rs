//! Execute only the native PAC helper, inside a bounded Linux sandbox.

use super::super::fs::{FileIdentity, create_new_private, unix_mode};
use super::{MAX_SETTING_BYTES, ProxyError, host_name, pac::parse_output};
use std::{
    fmt,
    fs::{self, DirBuilder, Permissions},
    io::{self, Read, Write},
    net::Ipv6Addr,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_SCRIPT_BYTES: usize = 256 * 1024;
const TEMP: &str = "/tmp";
const TIMEOUT: &str = "/usr/bin/timeout";
const PRLIMIT: &str = "/usr/bin/prlimit";
const BWRAP: &str = "/usr/bin/bwrap";
const PACTESTER: &str = "/usr/bin/pactester";
const HELPERS: [&str; 4] = [TIMEOUT, PRLIMIT, BWRAP, PACTESTER];

/// A private immutable byte snapshot of an explicitly selected PAC script.
#[derive(Clone)]
pub struct PacScript(Arc<TempScript>);

impl fmt::Debug for PacScript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PacScript { .. }")
    }
}

struct TempScript {
    directory: PathBuf,
    identity: Option<FileIdentity>,
}

impl TempScript {
    fn create() -> io::Result<Self> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for _ in 0..32 {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let directory = Path::new(TEMP).join(format!(
                "radiance-pac-{}-{time}-{serial}",
                std::process::id()
            ));
            match DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {
                    return Ok(Self {
                        directory,
                        identity: None,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    fn path(&self) -> PathBuf {
        self.directory.join("policy.pac")
    }
}

impl Drop for TempScript {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
        let _ = fs::remove_dir(&self.directory);
    }
}

impl PacScript {
    /// Capture the script without evaluating it. The caller is responsible for
    /// acquiring the bytes from the configured source with its own limits.
    pub fn new(bytes: &[u8]) -> Result<Self, ProxyError> {
        if bytes.is_empty()
            || bytes.len() > MAX_SCRIPT_BYTES
            || bytes.contains(&0)
            || std::str::from_utf8(bytes).is_err()
        {
            return Err(ProxyError::InvalidConfiguration);
        }
        let unavailable = |_| ProxyError::Unavailable;
        let mut script = TempScript::create().map_err(unavailable)?;
        let file = create_new_private(&script.path()).map_err(unavailable)?;
        (&file).write_all(bytes).map_err(unavailable)?;
        file.set_permissions(Permissions::from_mode(0o400))
            .map_err(unavailable)?;
        script.identity = Some(FileIdentity::from_metadata(
            &file.metadata().map_err(unavailable)?,
        ));
        Ok(Self(Arc::new(script)))
    }

    /// Evaluate the snapshot for a canonical HTTP(S) origin, without passing
    /// an origin request path, query string or credential to the helper.
    pub fn resolve(&self, destination: &str) -> Result<Option<String>, ProxyError> {
        self.resolve_with(destination, Path::new(PACTESTER))
    }

    fn resolve_with(&self, destination: &str, helper: &Path) -> Result<Option<String>, ProxyError> {
        let host = destination_host(destination)?;
        let path = self.0.path();
        if !self
            .0
            .identity
            .is_some_and(|identity| identity.matches(&path))
        {
            return Err(ProxyError::Unavailable);
        }
        let output = sandbox(
            helper,
            Some(&path),
            &["-p", "/policy.pac", "-u", destination, "-h", host],
        )?;
        parse_output(&output)
    }
}

/// Probe the optional helper inside the final sandbox. This may block.
pub fn pac_available() -> bool {
    HELPERS.iter().all(|path| executable(Path::new(path)))
        && sandbox(Path::new(PACTESTER), None, &["-v"]).is_ok_and(|value| !value.trim().is_empty())
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|info| info.is_file() && unix_mode(&info) & 0o111 != 0)
}

fn destination_host(destination: &str) -> Result<&str, ProxyError> {
    let invalid = ProxyError::InvalidConfiguration;
    if destination.len() > 1024
        || destination
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid);
    }
    let (scheme, authority) = destination.split_once("://").ok_or(invalid)?;
    if !matches!(scheme, "http" | "https") {
        return Err(invalid);
    }
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = if let Some(ip) = authority.strip_prefix('[') {
        let (address, rest) = ip.split_once(']').ok_or(invalid)?;
        address.parse::<Ipv6Addr>().map_err(|_| invalid)?;
        (
            address,
            if rest.is_empty() {
                None
            } else {
                Some(rest.strip_prefix(':').ok_or(invalid)?)
            },
        )
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        if !host_name(host) {
            return Err(invalid);
        }
        (host, port)
    };
    if port.is_some_and(|port| {
        !port.bytes().all(|byte| byte.is_ascii_digit())
            || port.parse::<u16>().map_or(true, |port| port == 0)
    }) {
        return Err(invalid);
    }
    Ok(host)
}

fn sandbox(helper: &Path, script: Option<&Path>, args: &[&str]) -> Result<String, ProxyError> {
    if !executable(helper) {
        return Err(ProxyError::Unavailable);
    }
    let mut command = Command::new(TIMEOUT);
    command
        .env_clear()
        .args([
            "--signal=KILL",
            "2s",
            PRLIMIT,
            "--as=536870912",
            "--cpu=2",
            "--fsize=1048576",
            "--",
            BWRAP,
        ])
        // Keep only the host network namespace for PAC DNS routines. Runtime
        // libraries and the three resolver files are visible read-only; the
        // user home, bus sockets on disk, and application environment are not.
        .args([
            "--unshare-all",
            "--share-net",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--cap-drop",
            "ALL",
            "--setenv",
            "LC_ALL",
            "C",
            "--setenv",
            "HOME",
            "/nonexistent",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--ro-bind-try",
            "/usr/lib64",
            "/usr/lib64",
            "--ro-bind-try",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind-try",
            "/etc/hosts",
            "/etc/hosts",
            "--ro-bind-try",
            "/etc/resolv.conf",
            "/etc/resolv.conf",
            "--ro-bind-try",
            "/etc/nsswitch.conf",
            "/etc/nsswitch.conf",
            "--dev",
            "/dev",
            "--size",
            "1048576",
            "--tmpfs",
            "/tmp",
            "--chdir",
            "/",
            "--ro-bind",
        ])
        .arg(helper)
        .arg("/pactester");
    if let Some(script) = script {
        command.arg("--ro-bind").arg(script).arg("/policy.pac");
    }
    let mut child = command
        .args(["--", "/pactester"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ProxyError::Unavailable)?;
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(ProxyError::Unavailable)
        .and_then(|pipe| {
            pipe.take((MAX_SETTING_BYTES + 1) as u64)
                .read_to_end(&mut output)
                .map_err(|_| ProxyError::Unavailable)
        });
    let status = child.wait().map_err(|_| ProxyError::Unavailable)?;
    if read.is_err() || !status.success() || output.len() > MAX_SETTING_BYTES {
        return Err(ProxyError::Unavailable);
    }
    String::from_utf8(output).map_err(|_| ProxyError::InvalidConfiguration)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_an_http_origin_without_sensitive_components() {
        assert_eq!(
            destination_host("https://example.test:8443/"),
            Ok("example.test")
        );
        assert_eq!(
            destination_host("http://[2001:db8::1]:8000"),
            Ok("2001:db8::1")
        );
        for bad in [
            "https://user@example.test",
            "https://example.test/file",
            "https://example.test/?q=secret",
            "https://example.test#fragment",
            "https://example.test/\n",
            "socks://example.test",
            "https://example.test:0",
            "https://example.test:443:80",
            "https://[localhost]:443",
            "https://",
        ] {
            assert_eq!(destination_host(bad), Err(ProxyError::InvalidConfiguration));
        }
    }

    #[test]
    fn snapshots_only_bounded_text_and_removes_private_files_on_drop() {
        for bytes in [
            b"".as_slice(),
            b"bad\0text",
            &[255],
            &vec![b'x'; MAX_SCRIPT_BYTES + 1],
        ] {
            assert_eq!(
                PacScript::new(bytes).unwrap_err(),
                ProxyError::InvalidConfiguration
            );
        }
        let bytes = b"function FindProxyForURL(url, host) { return 'DIRECT'; }";
        let script = PacScript::new(bytes).unwrap();
        let path = script.0.path();
        let directory = script.0.directory.clone();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(unix_mode(&fs::metadata(&directory).unwrap()) & 0o777, 0o700);
        assert_eq!(unix_mode(&fs::metadata(&path).unwrap()) & 0o777, 0o400);
        assert!(!format!("{script:?}").contains("policy"));
        drop(script);
        assert!(!path.exists());
        assert!(!directory.exists());
    }

    #[test]
    #[ignore = "requires bubblewrap and an explicitly supplied pactester binary"]
    fn isolated_evaluator_resolves_and_bounds_pac() {
        let helper = std::env::var_os("RADIANCE_TEST_PACTESTER")
            .map(PathBuf::from)
            .expect("set the fixture helper path");
        let script = PacScript::new(
            br#"
            function FindProxyForURL(url, host) {
                if (host === "direct.invalid") return "DIRECT";
                return "PROXY localhost:8080; DIRECT";
            }
        "#,
        )
        .unwrap();
        assert_eq!(
            script.resolve_with("https://direct.invalid", &helper),
            Ok(None)
        );
        assert_eq!(
            script.resolve_with("https://proxied.invalid", &helper),
            Ok(Some("http://localhost:8080".into())),
        );
        let bad = PacScript::new(b"function broken(").unwrap();
        assert!(bad.resolve_with("https://direct.invalid", &helper).is_err());
        let stuck = PacScript::new(b"function FindProxyForURL() { while (true) {} }").unwrap();
        let start = std::time::Instant::now();
        assert_eq!(
            stuck.resolve_with("https://direct.invalid", &helper),
            Err(ProxyError::Unavailable)
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(4));
    }
}
