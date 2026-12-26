//! A process-local boundary against accidental GIO origin metadata export.
//! The WebKit helper and its descendants receive a filtered session bus and
//! the built-in local VFS before any GIO or WebKit initialization. This is
//! not an additional sandbox against arbitrary compromised native code.
use std::{
    env, fs,
    io::{self, Read},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

const ALLOWED: &[&str] = &[
    "org.freedesktop.secrets",
    "org.freedesktop.portal.Desktop",
    "org.freedesktop.portal.Documents",
    "org.a11y.Bus",
    "ca.desrt.dconf",
];

/// The actual packaged WebKit runtime already depends on this executable on
/// Linux. Do not use a PATH-selected arbitrary executable or install one.
fn trusted_proxy() -> io::Result<&'static Path> {
    let path = Path::new("/usr/bin/xdg-dbus-proxy");
    let info = fs::metadata(path)?;
    if !info.is_file() || info.uid() != 0 || info.mode() & 0o022 != 0 || info.mode() & 0o111 == 0 {
        return Err(io::Error::other("untrusted session bus proxy"));
    }
    Ok(path)
}

pub struct NativeMetadataBoundary {
    proxy: Child,
    lifetime: Option<UnixStream>,
    address: String,
}

impl NativeMetadataBoundary {
    /// Allocate the proxy in the private browser-display directory. A
    /// readiness byte is received only once the filtered endpoint is live.
    pub fn start(directory: &Path) -> io::Result<Self> {
        let source = env::var("DBUS_SESSION_BUS_ADDRESS").map_err(io::Error::other)?;
        if !source.starts_with("unix:") || source.contains(';') || source.len() > 4096 {
            return Err(io::Error::other("unsupported session bus address"));
        }
        let info = fs::symlink_metadata(directory)?;
        if !info.is_dir() || !crate::fs::is_private(&info) {
            return Err(io::Error::other("metadata proxy directory is not private"));
        }
        let socket = directory.join("metadata-bus");
        let address = format!(
            "unix:path={}",
            socket
                .to_str()
                .ok_or_else(|| io::Error::other("non UTF-8 proxy path"))?
        );
        if address.len() > 100 || fs::symlink_metadata(&socket).is_ok() {
            return Err(io::Error::other("invalid metadata proxy socket"));
        }
        let (lifetime, child_side) = UnixStream::pair()?;
        lifetime.set_read_timeout(Some(Duration::from_secs(3)))?;
        let fd: std::os::fd::OwnedFd = child_side.into();
        let mut command = Command::new(trusted_proxy()?);
        command
            .arg("--fd=0")
            .arg(source)
            .arg(&socket)
            .arg("--filter")
            .args(ALLOWED.iter().map(|name| format!("--talk={name}")))
            .stdin(Stdio::from(fd))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let proxy = command.spawn()?;
        let mut result = Self {
            proxy,
            lifetime: Some(lifetime),
            address,
        };
        let mut byte = [0_u8; 1];
        if result
            .lifetime
            .as_mut()
            .expect("live control")
            .read_exact(&mut byte)
            .is_err()
            || result.proxy.try_wait()?.is_some()
            || !fs::symlink_metadata(&socket).is_ok_and(|m| m.file_type().is_socket())
        {
            return Err(io::Error::other("session bus proxy did not become ready"));
        }
        Ok(result)
    }

    /// Apply before spawning the browser host. Do not change the main
    /// Radiance process's session bus, proxy configuration, or clipboard.
    pub fn configure(&self, command: &mut Command) {
        command
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .env("GIO_USE_VFS", "local")
            .env_remove("GIO_EXTRA_MODULES")
            .env_remove("GIO_MODULE_DIR");
    }

    pub fn alive(&mut self) -> bool {
        self.proxy.try_wait().is_ok_and(|status| status.is_none())
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for NativeMetadataBoundary {
    fn drop(&mut self) {
        // Closing the control endpoint requests normal proxy shutdown. All
        // clients lose the filtered bus, rather than falling back to the real
        // session address. Reap only the child created by this boundary.
        self.lifetime.take();
        if self.proxy.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.proxy.kill();
        }
        let _ = self.proxy.wait();
    }
}
