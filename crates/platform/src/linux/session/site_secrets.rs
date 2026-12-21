//! Optional bridge to the user's Linux Secret Service through libsecret.
//! Call these blocking operations from a worker, never the UI thread.

use std::{
    fmt,
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const HELPER: &str = "/usr/bin/secret-tool";
const TIMEOUT: Duration = Duration::from_secs(8);
const MAX_ID_BYTES: usize = 128;
const MAX_PASSWORD_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringError {
    InvalidReference,
    InvalidPassword,
    Unavailable,
    TimedOut,
    OperationFailed,
}

impl fmt::Display for KeyringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReference => "Invalid site credential reference",
            Self::InvalidPassword => "Unsupported site credential password",
            Self::Unavailable => "The system keyring helper is unavailable",
            Self::TimedOut => "The system keyring did not respond in time",
            Self::OperationFailed => "The system keyring did not confirm the operation",
        })
    }
}

impl std::error::Error for KeyringError {}

pub fn store(id: &str, password: &str) -> Result<(), KeyringError> {
    with_helper(
        Command::new(HELPER),
        Operation::Store(password),
        id,
        TIMEOUT,
    )
    .map(|_| ())
}

pub fn lookup(id: &str) -> Result<Option<String>, KeyringError> {
    with_helper(Command::new(HELPER), Operation::Lookup, id, TIMEOUT)
}

/// A locked or absent entry may produce the same unsuccessful response from
/// libsecret clear. Never report deletion unless the keyring confirms it.
pub fn forget(id: &str) -> Result<(), KeyringError> {
    with_helper(Command::new(HELPER), Operation::Forget, id, TIMEOUT).map(|_| ())
}

enum Operation<'a> {
    Store(&'a str),
    Lookup,
    Forget,
}

fn valid_password(password: &str) -> bool {
    password.len() <= MAX_PASSWORD_BYTES && !password.chars().any(char::is_control)
}

fn with_helper(
    mut command: Command,
    operation: Operation<'_>,
    id: &str,
    timeout: Duration,
) -> Result<Option<String>, KeyringError> {
    if id.is_empty()
        || id.len() > MAX_ID_BYTES
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(KeyringError::InvalidReference);
    }

    // Keep the desktop session address, but do not pass unrelated environment
    // variables or opt into helper/debug behavior from the parent environment.
    command.env_clear();
    for name in [
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "HOME",
        "DISPLAY",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    // The values following these fixed options are only an opaque credential
    // identifier and static labels; neither the site nor the account is exposed.
    match operation {
        Operation::Store(password) => {
            if !valid_password(password) {
                return Err(KeyringError::InvalidPassword);
            }
            command.args(["store", "--label=Radiance site credential"]);
        }
        Operation::Lookup => {
            command.arg("lookup");
        }
        Operation::Forget => {
            command.arg("clear");
        }
    }
    command.args([
        "--",
        "application",
        "radiance",
        "kind",
        "site-login",
        "id",
        id,
    ]);

    // The absolute helper path is fixed. Check it before starting the child:
    // some Linux user-mode emulators report a missing executable as a child
    // exit rather than a spawn error. Still handle real spawn errors below.
    let program = Path::new(command.get_program());
    if program.is_absolute() {
        match program.try_exists() {
            Ok(true) => {}
            Ok(false) => return Err(KeyringError::Unavailable),
            Err(error) => return Err(helper_start_error(error)),
        }
    }

    let lookup = matches!(operation, Operation::Lookup);
    let mut child = command
        .stdin(if matches!(operation, Operation::Store(_)) {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if lookup {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if lookup {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(helper_start_error)?;
    let start = Instant::now();

    if let Operation::Store(password) = operation {
        // The input cap fits Linux's minimum atomic pipe write size. The
        // pipe is new and we write only once, then close it to signal EOF.
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut pipe| pipe.write_all(password.as_bytes()).is_ok());
        if !sent {
            stop_child(&mut child);
            return Err(KeyringError::OperationFailed);
        }
    }
    let status = wait_for_child(&mut child, start, timeout)?;
    if !status.success() {
        if lookup && status.code() == Some(1) {
            // This is how secret-tool distinguishes a missing item from a
            // failure (also status 1, but it writes a diagnostic to stderr).
            // Never retain, parse, or show the actual diagnostic.
            let mut stderr = child.stderr.take().ok_or(KeyringError::OperationFailed)?;
            if stderr
                .read(&mut [0])
                .map_err(|_| KeyringError::OperationFailed)?
                == 0
            {
                return Ok(None);
            }
        }
        return Err(KeyringError::OperationFailed);
    }
    if !lookup {
        return Ok(None);
    }

    // This trusted fixed helper does not spawn subprocesses inheriting these
    // pipes. Its exit closes its writer, so the bounded read cannot wait for
    // more data. If untrusted keyring data fills the pipe before exit, the
    // timeout kills the helper instead of collecting unlimited data.
    let mut bytes = Vec::with_capacity(MAX_PASSWORD_BYTES + 1);
    child
        .stdout
        .take()
        .ok_or(KeyringError::OperationFailed)?
        .take((MAX_PASSWORD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| KeyringError::OperationFailed)?;
    let password = String::from_utf8(bytes).map_err(|_| KeyringError::InvalidPassword)?;
    if !valid_password(&password) {
        return Err(KeyringError::InvalidPassword);
    }
    Ok(Some(password))
}

fn helper_start_error(error: io::Error) -> KeyringError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => KeyringError::Unavailable,
        _ => KeyringError::OperationFailed,
    }
}

fn wait_for_child(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> Result<ExitStatus, KeyringError> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(_) => {
                stop_child(child);
                return Err(KeyringError::OperationFailed);
            }
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            stop_child(child);
            return Err(KeyringError::TimedOut);
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, DirBuilder},
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    const TEST_TIMEOUT: Duration = Duration::from_secs(2);

    struct Mock {
        root: PathBuf,
    }

    impl Mock {
        fn new(script: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let root = std::env::temp_dir().join(format!(
                "radiance-test-site-secrets-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            DirBuilder::new().mode(0o700).create(&root).unwrap();
            let fixture = Self { root };
            let path = fixture.root.join("mock-secret-tool");
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();

            fixture
        }

        fn command(&self) -> Command {
            let mut command = Command::new("/bin/sh");
            command.arg(self.root.join("mock-secret-tool"));
            command
        }

        fn run(&self, operation: Operation<'_>, id: &str) -> Result<Option<String>, KeyringError> {
            with_helper(self.command(), operation, id, TEST_TIMEOUT)
        }
    }

    impl Drop for Mock {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn store_delivers_password_only_on_stdin_without_trimming_or_newline() {
        let mock = Mock::new(
            r#"
            [ "$#" -eq 9 ] && [ "$1" = store ] &&
            [ "$2" = "--label=Radiance site credential" ] && [ "$3" = -- ] &&
            [ "$4" = application ] && [ "$5" = radiance ] &&
            [ "$6" = kind ] && [ "$7" = site-login ] &&
            [ "$8" = id ] && [ "$9" = unique_123-ID ] || exit 7
            IFS= read -r raw && exit 8
            [ "$raw" = ' café:$#  ' ]
        "#,
        );
        assert_eq!(
            mock.run(Operation::Store(" café:$#  "), "unique_123-ID"),
            Ok(None)
        );
    }

    #[test]
    fn lookup_preserves_exact_password_bytes_including_empty() {
        let mock = Mock::new(
            r#"
            [ "$#" -eq 8 ] && [ "$1" = lookup ] && [ "$2" = -- ] &&
            [ "$3" = application ] && [ "$4" = radiance ] &&
            [ "$5" = kind ] && [ "$6" = site-login ] && [ "$7" = id ] || exit 7
            [ "$8" = empty ] || printf '%s' ' café:$#  '
        "#,
        );
        assert_eq!(
            mock.run(Operation::Lookup, "file"),
            Ok(Some(" café:$#  ".into()))
        );
        assert_eq!(
            mock.run(Operation::Lookup, "empty"),
            Ok(Some(String::new()))
        );
    }

    #[test]
    fn missing_and_error_are_redacted_and_clear_requires_confirmation() {
        let mock = Mock::new("exit 1");
        assert_eq!(mock.run(Operation::Lookup, "item"), Ok(None));
        assert_eq!(
            mock.run(Operation::Forget, "item"),
            Err(KeyringError::OperationFailed)
        );

        let mock = Mock::new("printf '%s' 'do not report this' >&2; exit 1");
        let error = mock.run(Operation::Lookup, "item").unwrap_err();
        assert_eq!(error, KeyringError::OperationFailed);
        assert!(!format!("{error} {error:?}").contains("do not report this"));

        let mock = Mock::new("[ \"$#\" -eq 8 ] && [ \"$1\" = clear ] && [ \"$8\" = item ]");
        assert_eq!(mock.run(Operation::Forget, "item"), Ok(None));
    }

    #[test]
    fn validates_lengths_identifiers_and_passwords() {
        let mock = Mock::new("exit 9");
        for id in [
            "",
            "https://site.example/",
            "scope/path",
            "contains space",
            "café",
        ] {
            assert_eq!(
                mock.run(Operation::Lookup, id),
                Err(KeyringError::InvalidReference)
            );
        }
        assert_eq!(
            mock.run(Operation::Lookup, &"x".repeat(MAX_ID_BYTES + 1)),
            Err(KeyringError::InvalidReference)
        );
        for value in [
            "one\nline",
            "with\0nul",
            "with\tcontrol",
            "carriage\rreturn",
            "unicode\u{85}control",
        ] {
            assert_eq!(
                mock.run(Operation::Store(value), "item"),
                Err(KeyringError::InvalidPassword)
            );
        }
        assert_eq!(
            mock.run(
                Operation::Store(&"x".repeat(MAX_PASSWORD_BYTES + 1)),
                "item"
            ),
            Err(KeyringError::InvalidPassword)
        );
        let mock = Mock::new(&format!(
            "IFS= read -r raw && exit 8; [ \"$(printf '%s' \"$raw\" | /usr/bin/wc -c)\" -eq {MAX_PASSWORD_BYTES} ]"
        ));
        assert_eq!(
            mock.run(Operation::Store(&"x".repeat(MAX_PASSWORD_BYTES)), "item"),
            Ok(None)
        );
        let mock = Mock::new(&format!("printf '%0{MAX_PASSWORD_BYTES}d' 0"));
        assert_eq!(
            mock.run(Operation::Lookup, "item"),
            Ok(Some("0".repeat(MAX_PASSWORD_BYTES)))
        );
        let mock = Mock::new(&format!("printf '%0{}d' 0", MAX_PASSWORD_BYTES + 1));
        assert_eq!(
            mock.run(Operation::Lookup, "item"),
            Err(KeyringError::InvalidPassword)
        );
        let mock = Mock::new("printf 'line\\n'");
        assert_eq!(
            mock.run(Operation::Lookup, "item"),
            Err(KeyringError::InvalidPassword)
        );
    }

    #[test]
    fn suppresses_non_session_environment_variables() {
        let mock = Mock::new("[ -z \"$RADIANCE_KEYRING_TEST\" ]");
        let mut command = mock.command();
        command.env("RADIANCE_KEYRING_TEST", "fixture");
        assert_eq!(
            with_helper(command, Operation::Lookup, "item", TEST_TIMEOUT),
            Ok(Some(String::new()))
        );
    }

    #[test]
    fn missing_helper_and_timeout_are_bounded() {
        let mock = Mock::new("exec /usr/bin/sleep 30");
        let start = Instant::now();
        let status = with_helper(
            mock.command(),
            Operation::Lookup,
            "item",
            Duration::from_millis(40),
        );
        assert_eq!(status, Err(KeyringError::TimedOut));
        assert!(start.elapsed() < TEST_TIMEOUT);
        assert_eq!(
            with_helper(
                Command::new(mock.root.join("absent")),
                Operation::Lookup,
                "item",
                TEST_TIMEOUT
            ),
            Err(KeyringError::Unavailable)
        );
    }
}
