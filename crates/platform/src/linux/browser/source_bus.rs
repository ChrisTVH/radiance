//! Private native browser accessibility source endpoint.
//! Requires existing offscreen rustix(process), storage zbus and tokio.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const DAEMON: &str = "/usr/bin/dbus-daemon";
// Standard distribution install locations; no inherited PATH or service-file
// command is accepted. Each candidate is independently checked as root-owned.
const REGISTRIES: [&str; 3] = [
    "/usr/libexec/at-spi2-registryd",
    "/usr/lib/at-spi2-registryd",
    "/usr/lib/at-spi2-core/at-spi2-registryd",
];
const REGISTRY_NAME: &str = "org.a11y.atspi.Registry";
const STARTUP: Duration = Duration::from_secs(3);

/// Existing private display directory is retained by Connection until the
/// source guard has been reaped. Never use a path supplied by web content.
fn private_directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o777 != 0o700
        || path.canonicalize()? != path
    {
        return Err(io::Error::other("untrusted accessibility directory"));
    }
    Ok(())
}

fn endpoint_address(directory: &Path, filename: &str) -> io::Result<(PathBuf, String)> {
    let path = directory.join(filename);
    let raw = path
        .to_str()
        .ok_or_else(|| io::Error::other("unsupported accessibility path"))?;
    if raw.len() > 100
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b))
    {
        return Err(io::Error::other("invalid accessibility endpoint"));
    }
    Ok((path.clone(), format!("unix:path={raw}")))
}

/// Both the real and unavailable source must have a private, valid endpoint.
/// DisplaySocket uses the longest filename to avoid an inaccessible fallback.
pub(super) fn compatible_display_directory(directory: &Path) -> bool {
    private_directory(directory).is_ok() && endpoint_address(directory, "a11y-disabled").is_ok()
}

fn endpoint(directory: &Path, filename: &str) -> io::Result<(PathBuf, String)> {
    let (path, address) = endpoint_address(directory, filename)?;
    if path.symlink_metadata().is_ok() {
        return Err(io::Error::other("accessibility endpoint already exists"));
    }
    Ok((path, address))
}

fn trusted_program(path: &str) -> io::Result<PathBuf> {
    let path = Path::new(path).canonicalize()?;
    let meta = fs::metadata(&path)?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.mode() & 0o111 == 0 {
        return Err(io::Error::other("untrusted accessibility executable"));
    }
    for ancestor in path.ancestors().skip(1) {
        let meta = fs::metadata(ancestor)?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(io::Error::other(
                "untrusted accessibility executable directory",
            ));
        }
    }
    Ok(path)
}

fn trusted_registry_program() -> io::Result<PathBuf> {
    REGISTRIES
        .iter()
        .find_map(|path| trusted_program(path).ok())
        .ok_or_else(|| io::Error::other("trusted accessibility registry unavailable"))
}

/// Child guards are created immediately after spawn, even before readiness.
/// A failed partial startup and ordinary retirement both reap their own child.
struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn spawn_child(
    launcher: &Path,
    kind: &str,
    directory: &Path,
    stdout: Stdio,
) -> io::Result<OwnedChild> {
    let parent = rustix::process::getpid().as_raw_pid();
    let mut command = basic_command(launcher, directory);
    command
        .arg("--a11y-source-child")
        .arg(kind)
        .arg(parent.to_string())
        .arg(directory)
        .stdout(stdout);
    Ok(OwnedChild(command.spawn()?))
}

/// Invoked by the trusted packaged browser helper before GTK/GIO start.
/// Set the death signal *after* exec in safe Rust, then verify the parent
/// both before and after setting it. Never use pre_exec or unsafe code.
pub fn exec_child(kind: &str, parent: i32, directory: &Path) -> io::Result<()> {
    let expected = rustix::process::Pid::from_raw(parent)
        .ok_or_else(|| io::Error::other("invalid source owner"))?;
    if rustix::process::getppid() != Some(expected) {
        return Err(io::Error::other("source owner disappeared"));
    }
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::KILL))?;
    if rustix::process::getppid() != Some(expected) {
        return Err(io::Error::other("source owner disappeared"));
    }
    let expected_exe = crate::fs::trusted_sibling_executable("radiance")?;
    if fs::read_link(format!("/proc/{parent}/exe"))? != expected_exe {
        return Err(io::Error::other("source owner is not the packaged desktop"));
    }
    private_directory(directory)?;
    let (socket, address) = endpoint_address(directory, "a11y-src")?;
    let mut command = match kind {
        "daemon" => {
            let (_, verified) = endpoint(directory, "a11y-src")?;
            let config = directory.join("a11y.conf");
            let stat = fs::symlink_metadata(&config)?;
            if !stat.is_file()
                || stat.uid() != rustix::process::geteuid().as_raw()
                || stat.mode() & 0o777 != 0o600
                || stat.len() > 4096
                || fs::read_to_string(&config)?
                    != daemon_config(rustix::process::geteuid().as_raw(), &verified)
            {
                return Err(io::Error::other("invalid source configuration"));
            }
            let mut command = basic_command(&trusted_program(DAEMON)?, directory);
            command
                .arg("--nofork")
                .arg("--nopidfile")
                .arg("--nosyslog")
                .arg("--print-address=1")
                .arg(format!("--config-file={}", config.display()))
                .stdout(Stdio::inherit());
            command
        }
        "registry" => {
            verify_socket(&socket)?;
            let mut command = basic_command(&trusted_registry_program()?, directory);
            command
                .env("AT_SPI_BUS_ADDRESS", &address)
                .env("DBUS_SESSION_BUS_ADDRESS", &address)
                .env("DBUS_SYSTEM_BUS_ADDRESS", &address)
                .env("ATSPI_DISABLE_P2P", "1");
            command
        }
        _ => return Err(io::Error::other("unknown source child")),
    };
    // No argv or untrusted environment selects the executable.
    Err(command.exec())
}

fn daemon_config(uid: u32, address: &str) -> String {
    // No system config include, service directory, or auto-activation.
    // Filesystem owner checks and EXTERNAL auth protect accidental cross-user
    // access; this is not protection against arbitrary same-UID native code.
    format!(
        r#"<busconfig>
            <type>accessibility</type>
            <listen>{address}</listen>
            <auth>EXTERNAL</auth>
            <policy context="default">
                <deny user="*"/>
                <allow user="{uid}"/>
                <allow send_destination="*"/>
                <allow receive_sender="*"/>
                <allow own="*"/>
            </policy>
            <limit name="max_message_size">8388608</limit>
            <limit name="max_incoming_bytes">33554432</limit>
            <limit name="max_outgoing_bytes">33554432</limit>
            <limit name="max_completed_connections">512</limit>
            <limit name="max_connections_per_user">512</limit>
            <limit name="max_incomplete_connections">64</limit>
            <limit name="auth_timeout">5000</limit>
        </busconfig>"#,
    )
}

fn basic_command(program: &Path, directory: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", directory)
        .env("XDG_CONFIG_HOME", directory)
        .env("XDG_CACHE_HOME", directory)
        .env("XDG_STATE_HOME", directory)
        .env("XDG_DATA_HOME", directory)
        .env("XDG_RUNTIME_DIR", directory)
        .env("GIO_USE_VFS", "local")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn checked_address(mut receiver: UnixStream, expected: &str) -> io::Result<String> {
    let start = Instant::now();
    let mut bytes = Vec::with_capacity(160);
    loop {
        let remaining = STARTUP.saturating_sub(start.elapsed());
        if remaining.is_zero() || bytes.len() >= 256 {
            return Err(io::Error::other("accessibility daemon readiness expired"));
        }
        receiver.set_read_timeout(Some(remaining))?;
        let mut byte = [0; 1];
        receiver.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        bytes.push(byte[0]);
    }
    let line = std::str::from_utf8(&bytes)
        .map_err(|_| io::Error::other("invalid accessibility readiness"))?;
    let guid = line
        .strip_prefix(expected)
        .and_then(|tail| tail.strip_prefix(",guid="))
        .filter(|guid| guid.len() == 32 && guid.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| io::Error::other("accessibility daemon returned a different endpoint"))?;
    Ok(guid.to_owned())
}

fn verify_socket(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() || metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::Error::other("invalid source accessibility socket"));
    }
    // D-Bus may create the socket mode 0777 intentionally. Its containing
    // directory was already 0700 before spawn; narrow the socket as well.
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o777 != 0o600
    {
        return Err(io::Error::other(
            "invalid source accessibility socket permission",
        ));
    }
    Ok(())
}

/// The broker must use the verified endpoint and GetId captured here, not
/// the desktop's session address or an arbitrary name from an AT client.
pub struct SourceBus {
    // Declaration order: kill registry before daemon.
    registry: OwnedChild,
    daemon: OwnedChild,
    address: String,
    bus_id: String,
    auth_guid: String,
}

impl SourceBus {
    pub fn start(directory: &Path, launcher: &Path) -> io::Result<Self> {
        private_directory(directory)?;
        trusted_program(DAEMON)?;
        trusted_registry_program()?;
        let (path, address) = endpoint(directory, "a11y-src")?;
        let config_path = directory.join("a11y.conf");
        let mut config = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&config_path)?;
        config
            .write_all(daemon_config(rustix::process::geteuid().as_raw(), &address).as_bytes())?;
        drop(config);
        let deadline = Instant::now() + STARTUP;
        let (receive, send) = UnixStream::pair()?;
        let writer: OwnedFd = send.into();
        let mut daemon = spawn_child(launcher, "daemon", directory, Stdio::from(writer))?;
        let address_guid = checked_address(receive, &address)?;
        verify_socket(&path)?;
        let mut registry = spawn_child(launcher, "registry", directory, Stdio::null())?;
        let bus_id = wait_registry(
            format!("{address},guid={address_guid}"),
            registry.0.id(),
            deadline.saturating_duration_since(Instant::now()),
        )?;
        if daemon.0.try_wait()?.is_some() || registry.0.try_wait()?.is_some() {
            return Err(io::Error::other("source accessibility process exited"));
        }
        Ok(Self {
            registry,
            daemon,
            address,
            bus_id,
            auth_guid: address_guid,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }
    pub fn bus_id(&self) -> &str {
        &self.bus_id
    }
    pub fn auth_guid(&self) -> &str {
        &self.auth_guid
    }
    pub fn alive(&mut self) -> bool {
        matches!(self.daemon.0.try_wait(), Ok(None))
            && matches!(self.registry.0.try_wait(), Ok(None))
    }

    pub fn configure(&self, command: &mut Command) {
        configure_host(command, &self.address, true);
    }
}

/// A fresh opaque document identity, never derived from content, profile,
/// URL or tab title. The same token cannot refer to a later document.
pub fn fresh_view_token() -> io::Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut random = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| io::Error::other("source view identity unavailable"))?;
    let mut token = String::from("radiance-web-source-");
    use std::fmt::Write as _;
    for byte in random {
        write!(&mut token, "{byte:02x}").expect("writing to String");
    }
    Ok(token)
}

/// Prevent all public fallback even when AT-SPI is missing. This branch must
/// be tested with real WebKit sandbox enabled before production adoption:
/// a disconnected source proxy might affect WebProcess startup.
pub fn configure_disabled(directory: &Path, command: &mut Command) -> io::Result<()> {
    private_directory(directory)?;
    let (_, inaccessible) = endpoint(directory, "a11y-disabled")?;
    configure_host(command, &inaccessible, false);
    Ok(())
}

fn configure_host(command: &mut Command, address: &str, enabled: bool) {
    // GTK and WebKit cache AT_SPI_BUS_ADDRESS at initialisation. Do not
    // duplicate this into the desktop process environment or replace
    // WebKit's own sandbox-local endpoint via WEBKIT_A11Y_BUS_ADDRESS.
    command
        .env("AT_SPI_BUS_ADDRESS", address)
        .env("GTK_A11Y", if enabled { "atspi" } else { "none" })
        .env("ATSPI_DISABLE_P2P", "1")
        .env_remove("WEBKIT_A11Y_BUS_ADDRESS")
        .env_remove("WEBKIT_ENABLE_A11Y_DBUS_PROXY_LOGGING")
        .env_remove("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS")
        .env_remove("NO_AT_BRIDGE");
}

fn wait_registry(address: String, expected_pid: u32, timeout: Duration) -> io::Result<String> {
    // A synchronous caller cannot block its existing Tokio executor inside
    // another runtime. This short verifier owns its explicit source link.
    // No child is spawned on this short-lived thread.
    thread::Builder::new()
        .name("a11y-source-ready".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async move {
                tokio::time::timeout(timeout, async move {
                    let error =
                        |_| io::Error::other("source accessibility D-Bus verification failed");
                    let connection = zbus::connection::Builder::address(address.as_str())
                        .build()
                        .await
                        .map_err(error)?;
                    let proxy = zbus::fdo::DBusProxy::new(&connection)
                        .await
                        .map_err(|_| io::Error::other("source accessibility D-Bus proxy failed"))?;
                    let bus_id = proxy
                        .get_id()
                        .await
                        .map_err(|_| io::Error::other("source bus ID failed"))?;
                    let bus_id = bus_id.to_string();
                    loop {
                        let name = zbus::names::BusName::try_from(REGISTRY_NAME)
                            .map_err(|_| io::Error::other("invalid registry name"))?;
                        if let Ok(owner) = proxy.get_name_owner(name).await {
                            let pid = proxy
                                .get_connection_unix_process_id(owner.into())
                                .await
                                .map_err(|_| io::Error::other("source registry PID failed"))?;
                            if pid == expected_pid {
                                return Ok(bus_id);
                            }
                            return Err(io::Error::other("source accessibility registry replaced"));
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .map_err(|_| io::Error::other("source registry readiness expired"))?
            })
        })?
        .join()
        .map_err(|_| io::Error::other("source accessibility verifier stopped"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    struct Scratch(PathBuf);
    impl Scratch {
        fn create() -> Self {
            let path = PathBuf::from(format!(
                "/tmp/rad-a11y-source-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn document_tokens_are_opaque_and_not_reused() {
        let a = fresh_view_token().unwrap();
        let b = fresh_view_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), "radiance-web-source-".len() + 32);
        assert!(
            a.strip_prefix("radiance-web-source-")
                .unwrap()
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
        );
    }

    #[test]
    fn fallback_config_is_nonpublic_and_never_empty() {
        let scratch = Scratch::create();
        let mut cmd = Command::new("/usr/bin/true");
        configure_disabled(&scratch.0, &mut cmd).unwrap();
        let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(
            env.get(std::ffi::OsStr::new("GTK_A11Y")),
            Some(&Some(std::ffi::OsStr::new("none")))
        );
        let address = env
            .get(std::ffi::OsStr::new("AT_SPI_BUS_ADDRESS"))
            .unwrap()
            .unwrap();
        assert!(
            address
                .to_str()
                .unwrap()
                .starts_with("unix:path=/tmp/rad-a11y-source-test-")
        );
        assert!(!scratch.0.join("a11y-disabled").exists());
        assert_eq!(
            env.get(std::ffi::OsStr::new("WEBKIT_A11Y_BUS_ADDRESS")),
            Some(&None)
        );
        assert_eq!(
            env.get(std::ffi::OsStr::new(
                "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS"
            )),
            Some(&None)
        );
    }
}

mod anchor;
pub use anchor::{ResolvedSource, SourceEndpoint};
