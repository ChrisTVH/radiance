//! Native delivery of Radiance desktop notifications through notify-send.

use std::{
    fmt::Write,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const MAX_SIDE: usize = 64;
const RGBA: usize = 4;

/// An icon prepared for a desktop notification. The native representation is
/// private so callers can supply pixels rather than platform command options.
pub struct Icon(String);

impl Icon {
    pub fn from_rgba(side: usize, pixels: &[u8]) -> Option<Self> {
        // Keep the encoded Freedesktop image hint below the Linux argument limit.
        if !(1..=MAX_SIDE).contains(&side) || pixels.len() != side * side * RGBA {
            return None;
        }
        let mut hint = format!(
            "variant:image-data:({side},{side},{},true,8,{RGBA},@ay [",
            side * RGBA,
        );
        for (index, byte) in pixels.iter().enumerate() {
            if index != 0 {
                hint.push(',');
            }
            write!(hint, "{byte}").expect("writing to a String does not fail");
        }
        hint.push_str("])");
        Some(Self(hint))
    }
}

/// Ask the desktop to show an alert. This blocks; call from a worker.
pub fn send(icon: &Icon, title: &str, body: &str) -> bool {
    send_with(
        Command::new("notify-send"),
        Some(icon),
        title,
        body,
        SEND_TIMEOUT,
    )
}

fn send_with(
    mut command: Command,
    icon: Option<&Icon>,
    title: &str,
    body: &str,
    timeout: Duration,
) -> bool {
    if let Some(icon) = icon {
        command
            .arg("--app-name=Radiance")
            .arg("--hint")
            .arg(&icon.0);
    } else {
        command.arg("--app-name=Radiance");
    }
    let Ok(mut child) = command
        .args(["--", title, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {}
            Err(_) => break,
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        thread::sleep(remaining.min(POLL_INTERVAL));
    }

    // The child may have exited just after try_wait; in either case reap it.
    let _ = child.kill();
    let _ = child.wait();
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fake_sender(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        // The test helper interprets only a fixed script, never the alert strings.
        command.args(["-c", script, "fake-notify-send"]);
        command
    }

    #[test]
    fn passes_literal_arguments_to_sender_and_checks_exit_status() {
        let script = r#"[ "$#" -eq 6 ] &&
            [ "$1" = '--app-name=Radiance' ] &&
            [ "$2" = '--hint' ] &&
            case "$3" in
                'variant:image-data:(1,1,4,true,8,4,@ay ['*) true;;
                *) false;;
            esac &&
            [ "$4" = '--' ] &&
            [ "$5" = '--title' ] &&
            [ "$6" = 'Done; $literal' ]"#;
        assert!(send_with(
            fake_sender(script),
            Some(&Icon::from_rgba(1, &[0, 1, 2, 255]).unwrap()),
            "--title",
            "Done; $literal",
            SEND_TIMEOUT,
        ));
        assert!(!send_with(
            fake_sender("exit 1"),
            None,
            "Title",
            "Body",
            SEND_TIMEOUT,
        ));
    }

    #[test]
    fn encodes_rgba_and_bounds_the_native_hint() {
        let icon = Icon::from_rgba(1, &[0, 1, 2, 255]).unwrap();
        assert_eq!(
            icon.0,
            "variant:image-data:(1,1,4,true,8,4,@ay [0,1,2,255])"
        );
        assert!(Icon::from_rgba(0, &[]).is_none());
        assert!(Icon::from_rgba(MAX_SIDE + 1, &[]).is_none());
        assert!(Icon::from_rgba(1, &[0, 0, 0]).is_none());
        assert!(
            Icon::from_rgba(MAX_SIDE, &[255; MAX_SIDE * MAX_SIDE * RGBA])
                .unwrap()
                .0
                .len()
                < 100_000
        );
    }

    #[test]
    fn terminates_an_unresponsive_sender() {
        assert!(!send_with(
            fake_sender("exec /usr/bin/sleep 10"),
            None,
            "Title",
            "Body",
            Duration::from_millis(35),
        ));
    }
}
