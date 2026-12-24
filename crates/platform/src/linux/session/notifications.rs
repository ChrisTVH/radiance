//! Native delivery of Radiance desktop notifications through notify-send.

use std::{
    fmt::Write,
    fs,
    io::ErrorKind,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const MAX_SIDE: usize = 64;
const RGBA: usize = 4;
const MAX_SOUND_PATH_BYTES: usize = 4096;
const SUPPRESS_SOUND: &str = "boolean:suppress-sound:true";

/// A request to the desktop notification server, not a direct playback action.
/// The server remains responsible for sound, volume, and Do Not Disturb.
#[derive(Clone, Copy, Debug)]
pub enum Sound<'a> {
    Desktop,
    Silent,
    File(&'a Path),
}

impl Sound<'_> {
    fn add_hint(self, command: &mut Command) {
        match self {
            Self::Desktop => {}
            Self::Silent => {
                command.args(["--hint", SUPPRESS_SOUND]);
            }
            Self::File(path) => {
                let Some(value) = sound_path(path) else {
                    command.args(["--hint", SUPPRESS_SOUND]);
                    return;
                };
                command
                    .arg("--hint")
                    .arg(format!("string:sound-file:{value}"));
            }
        }
    }
}

fn sound_path(path: &Path) -> Option<&str> {
    path.to_str().filter(|value| {
        path.is_absolute()
            && value.len() <= MAX_SOUND_PATH_BYTES
            && !value.chars().any(char::is_control)
            && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
    })
}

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

/// What can be confirmed about a request to the notification service.
/// The desktop may accept a request without displaying or playing it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Accepted,
    SenderMissing,
    Unconfirmed,
}

/// Ask the desktop to show an alert. This blocks; call from a worker.
pub fn send(icon: &Icon, title: &str, body: &str) -> bool {
    send_with_sound(icon, title, body, Sound::Desktop)
}

/// Deliver a notification with a sound hint. Audio is never played directly.
/// A successful result means the notification was sent, not that it was audible.
pub fn send_with_sound(icon: &Icon, title: &str, body: &str, sound: Sound<'_>) -> bool {
    send_report(icon, title, body, sound) == Delivery::Accepted
}

/// Report only what the sender can confirm. Do not infer quiet mode from an exit code.
pub fn send_report(icon: &Icon, title: &str, body: &str, sound: Sound<'_>) -> Delivery {
    send_with(
        Command::new("notify-send"),
        Some(icon),
        title,
        body,
        sound,
        SEND_TIMEOUT,
    )
}

fn send_with(
    mut command: Command,
    icon: Option<&Icon>,
    title: &str,
    body: &str,
    sound: Sound<'_>,
    timeout: Duration,
) -> Delivery {
    if let Some(icon) = icon {
        command
            .arg("--app-name=Radiance")
            .arg("--hint")
            .arg(&icon.0);
    } else {
        command.arg("--app-name=Radiance");
    }
    sound.add_hint(&mut command);
    let mut child = match command
        .args(["--", title, &super::markup::text(body)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == ErrorKind::NotFound => return Delivery::SenderMissing,
        Err(_) => return Delivery::Unconfirmed,
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Delivery::Accepted,
            Ok(Some(_)) => return Delivery::Unconfirmed,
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
    Delivery::Unconfirmed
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
            [ "$6" = 'Done; $literal &lt;b&gt;A &amp; B&lt;/b&gt;' ]"#;
        assert_eq!(
            send_with(
                fake_sender(script),
                Some(&Icon::from_rgba(1, &[0, 1, 2, 255]).unwrap()),
                "--title",
                "Done; $literal <b>A & B</b>",
                Sound::Desktop,
                SEND_TIMEOUT,
            ),
            Delivery::Accepted
        );
        assert_eq!(
            send_with(
                fake_sender("exit 1"),
                None,
                "Title",
                "Body",
                Sound::Desktop,
                SEND_TIMEOUT,
            ),
            Delivery::Unconfirmed
        );
    }

    #[test]
    fn missing_sender_is_distinct_from_an_unconfirmed_notification() {
        assert_eq!(
            send_with(
                Command::new("/dev/null/notify-send"),
                None,
                "Title",
                "Body",
                Sound::Silent,
                SEND_TIMEOUT
            ),
            Delivery::Unconfirmed
        );
        let missing_path = std::env::temp_dir().join(format!(
            "radiance-missing-notification-sender-{}",
            std::process::id()
        ));
        assert!(!missing_path.exists());
        let missing = Command::new(missing_path);
        assert_eq!(
            send_with(missing, None, "Title", "Body", Sound::Silent, SEND_TIMEOUT),
            Delivery::SenderMissing
        );
    }

    #[test]
    fn sends_one_literal_path_hint_and_never_requests_direct_playback() {
        use std::path::PathBuf;
        let mut dir = std::env::temp_dir();
        dir.push(format!("radiance-sound-fixture-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("test: sound; $literal.wav");
        let link = dir.join("link.wav");
        fs::write(&path, []).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();

        // Compare the actual sender argument bytes without shell interpolation.
        let expected = format!("string:sound-file:{}", path.display());
        let mut command = Command::new("unused");
        Sound::File(&path).add_hint(&mut command);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--hint", &expected]
        );
        for invalid in [
            Sound::Silent,
            Sound::File(Path::new("relative.wav")),
            Sound::File(Path::new("/unused/wrong\nname.wav")),
            Sound::File(&link),
            Sound::File(&dir),
            Sound::File(&PathBuf::from(format!(
                "/{}",
                "a".repeat(MAX_SOUND_PATH_BYTES)
            ))),
        ] {
            let mut command = Command::new("unused");
            invalid.add_hint(&mut command);
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                ["--hint", SUPPRESS_SOUND]
            );
        }
        let mut command = fake_sender(
            r#"[ "$#" -eq 6 ] &&
            [ "$1" = '--app-name=Radiance' ] &&
            [ "$2" = '--hint' ] &&
            [ "$3" = "$EXPECTED_SOUND_HINT" ] &&
            [ "$4" = '--' ] &&
            [ "$5" = 'Title' ] &&
            [ "$6" = 'Body' ]"#,
        );
        command.env("EXPECTED_SOUND_HINT", expected);
        assert_eq!(
            send_with(
                command,
                None,
                "Title",
                "Body",
                Sound::File(&path),
                SEND_TIMEOUT
            ),
            Delivery::Accepted
        );
        fs::remove_dir_all(dir).unwrap();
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
        assert_eq!(
            send_with(
                fake_sender("exec /usr/bin/sleep 10"),
                None,
                "Title",
                "Body",
                Sound::Desktop,
                Duration::from_millis(35),
            ),
            Delivery::Unconfirmed
        );
    }
}
