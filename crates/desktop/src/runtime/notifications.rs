use std::{
    fmt::Write,
    process::{Command, Stdio},
    sync::{LazyLock, OnceLock},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationKind {
    Completed,
    NetworkFailed,
    Restarted,
    ActionRequired,
    Started,
}

impl NotificationKind {
    pub(crate) const ALL: [Self; 5] = [
        Self::Completed,
        Self::NetworkFailed,
        Self::Restarted,
        Self::ActionRequired,
        Self::Started,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}

const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const ICON_SOURCE_SIDE: usize = 128;
const ICON_SIDE: usize = ICON_SOURCE_SIDE / 2;
const RGBA: usize = 4;
const ICON_PIXELS: &[u8; ICON_SOURCE_SIDE * ICON_SOURCE_SIDE * RGBA] =
    include_bytes!("../../assets/radiance.rgba");
const ICON_LEN: usize = ICON_SIDE * ICON_SIDE * RGBA;
const BADGES: &[u8; ICON_LEN * NotificationKind::ALL.len()] =
    include_bytes!("../../assets/notification-badges.rgba");
static ICON_HINT: LazyLock<String> = LazyLock::new(icon_hint);
static BADGE_HINTS: [OnceLock<String>; NotificationKind::ALL.len()] =
    [const { OnceLock::new() }; NotificationKind::ALL.len()];

fn notification_icon(kind: Option<NotificationKind>) -> &'static str {
    match kind {
        None => ICON_HINT.as_str(),
        Some(kind) => {
            let index = kind.index();
            BADGE_HINTS[index]
                .get_or_init(|| encode_icon(&BADGES[index * ICON_LEN..(index + 1) * ICON_LEN]))
                .as_str()
        }
    }
}

fn icon_hint() -> String {
    // Freedesktop image-data uses packed RGBA rows. A 2× reduction keeps
    // the serialized GVariant well below Linux's per-argument size limit.
    let mut pixels = [0u8; ICON_LEN];
    for y in 0..ICON_SIDE {
        for x in 0..ICON_SIDE {
            let top = (y * 2 * ICON_SOURCE_SIDE + x * 2) * RGBA;
            let bottom = top + ICON_SOURCE_SIDE * RGBA;
            let mut alpha = 0u32;
            let mut channels = [0u32; 3];
            for start in [top, top + RGBA, bottom, bottom + RGBA] {
                let pixel = &ICON_PIXELS[start..start + RGBA];
                let a = u32::from(pixel[3]);
                alpha += a;
                for (sum, value) in channels.iter_mut().zip(pixel) {
                    *sum += u32::from(*value) * a;
                }
            }
            let rgb = channels.map(|sum| (sum + alpha / 2).checked_div(alpha).unwrap_or(0) as u8);
            let index = (y * ICON_SIDE + x) * RGBA;
            pixels[index..index + RGBA].copy_from_slice(&[
                rgb[0],
                rgb[1],
                rgb[2],
                ((alpha + 2) / 4) as u8,
            ]);
        }
    }
    encode_icon(&pixels)
}

fn encode_icon(pixels: &[u8]) -> String {
    let mut hint = format!(
        "variant:image-data:({ICON_SIDE},{ICON_SIDE},{},true,8,{RGBA},@ay [",
        ICON_SIDE * RGBA,
    );
    for (index, byte) in pixels.iter().enumerate() {
        if index != 0 {
            hint.push(',');
        }
        write!(hint, "{byte}").expect("writing to a String does not fail");
    }
    hint.push_str("])");
    hint
}

/// Ask the local desktop to show an alert. Call this from a worker, not the UI.
pub(crate) fn send(
    kind: Option<NotificationKind>,
    title: &'static str,
    body: &'static str,
) -> bool {
    send_with(
        Command::new("notify-send"),
        Some(notification_icon(kind)),
        title,
        body,
        SEND_TIMEOUT,
    )
}

fn send_with(
    mut command: Command,
    hint: Option<&str>,
    title: &str,
    body: &str,
    timeout: Duration,
) -> bool {
    if let Some(icon) = hint {
        command.arg("--app-name=Radiance").arg("--hint").arg(icon);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_sender(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        // The test helper interprets only a fixed script, never the alert strings.
        command.args(["-c", script, "fake-notify-send"]);
        command
    }

    #[test]
    fn notification_kinds_keep_their_preference_indices() {
        assert_eq!(
            NotificationKind::ALL,
            [
                NotificationKind::Completed,
                NotificationKind::NetworkFailed,
                NotificationKind::Restarted,
                NotificationKind::ActionRequired,
                NotificationKind::Started,
            ]
        );
        assert_eq!(
            NotificationKind::ALL.map(NotificationKind::index),
            [0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn passes_literal_arguments_to_sender_and_checks_exit_status() {
        let script = r#"[ "$#" -eq 6 ] &&
            [ "$1" = '--app-name=Radiance' ] &&
            [ "$2" = '--hint' ] &&
            case "$3" in
                'variant:image-data:(64,64,256,true,8,4,@ay ['*) true;;
                *) false;;
            esac &&
            [ "$4" = '--' ] &&
            [ "$5" = '--title' ] &&
            [ "$6" = 'Done; $literal' ]"#;
        assert!(send_with(
            fake_sender(script),
            Some(notification_icon(None)),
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
    fn icon_hint_contains_rgba_with_transparent_and_opaque_pixels() {
        let prefix = "variant:image-data:(64,64,256,true,8,4,@ay [";
        assert!(ICON_HINT.len() < 100_000);
        let values = ICON_HINT
            .strip_prefix(prefix)
            .unwrap()
            .strip_suffix("])")
            .unwrap();
        let pixels: Vec<u8> = values
            .split(',')
            .map(|value| value.parse().unwrap())
            .collect();
        assert_eq!(pixels.len(), ICON_SIDE * ICON_SIDE * RGBA);
        assert_eq!(&pixels[..RGBA], &[0, 0, 0, 0]);
        assert!(
            pixels
                .as_chunks::<RGBA>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 255)
        );
        assert!(
            pixels
                .as_chunks::<RGBA>()
                .0
                .iter()
                .any(|pixel| (1..255).contains(&pixel[3]))
        );
    }

    #[test]
    fn each_alert_uses_the_approved_colour_and_a_distinct_icon() {
        let colours = [
            [0xa5, 0xd5, 0xba],
            [0xef, 0xa7, 0xa4],
            [0xa8, 0xcc, 0xdf],
            [0xef, 0xcc, 0x90],
            [0xc1, 0xa3, 0xf6],
        ];
        let plain = notification_icon(None);
        for (index, kind) in NotificationKind::ALL.into_iter().enumerate() {
            let image = &BADGES[index * ICON_LEN..(index + 1) * ICON_LEN];
            assert!(
                image
                    .as_chunks::<RGBA>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] == colours[index])
            );
            assert_eq!(image[3], 0);
            assert!(
                image
                    .as_chunks::<RGBA>()
                    .0
                    .iter()
                    .any(|pixel| (1..255).contains(&pixel[3]))
            );
            let hint = notification_icon(Some(kind));
            assert_eq!(hint, encode_icon(image));
            assert_ne!(hint, plain);
            assert!(hint.len() < 100_000);
        }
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
