use radiance_platform::notifications::Icon;
use std::sync::{LazyLock, OnceLock};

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

const ICON_SOURCE_SIDE: usize = 128;
const ICON_SIDE: usize = ICON_SOURCE_SIDE / 2;
const RGBA: usize = 4;
const ICON_PIXELS: &[u8; ICON_SOURCE_SIDE * ICON_SOURCE_SIDE * RGBA] =
    include_bytes!("../../assets/radiance.rgba");
const ICON_LEN: usize = ICON_SIDE * ICON_SIDE * RGBA;
const BADGES: &[u8; ICON_LEN * NotificationKind::ALL.len()] =
    include_bytes!("../../assets/notification-badges.rgba");
static ICON: LazyLock<Icon> = LazyLock::new(|| {
    Icon::from_rgba(ICON_SIDE, &app_icon_pixels()).expect("fixed notification icon dimensions")
});
static BADGE_ICONS: [OnceLock<Icon>; NotificationKind::ALL.len()] =
    [const { OnceLock::new() }; NotificationKind::ALL.len()];

fn notification_icon(kind: Option<NotificationKind>) -> &'static Icon {
    match kind {
        None => &ICON,
        Some(kind) => {
            let index = kind.index();
            BADGE_ICONS[index].get_or_init(|| {
                Icon::from_rgba(ICON_SIDE, badge_pixels(index))
                    .expect("fixed notification badge dimensions")
            })
        }
    }
}

fn badge_pixels(index: usize) -> &'static [u8] {
    &BADGES[index * ICON_LEN..(index + 1) * ICON_LEN]
}

fn app_icon_pixels() -> [u8; ICON_LEN] {
    // Preserve alpha while downsampling the application artwork by 2×.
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
    pixels
}

pub(crate) fn send(
    kind: Option<NotificationKind>,
    title: &'static str,
    body: &'static str,
) -> bool {
    radiance_platform::notifications::send(notification_icon(kind), title, body)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn app_icon_contains_rgba_with_transparent_and_opaque_pixels() {
        let pixels = app_icon_pixels();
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
        let plain = app_icon_pixels();
        let mut previous = Vec::new();
        for (index, _) in NotificationKind::ALL.into_iter().enumerate() {
            let image = badge_pixels(index);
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
            assert_ne!(image, &plain);
            assert!(!previous.contains(&image));
            previous.push(image);
        }
    }
}
