use super::notifications::NotificationKind;
use std::sync::LazyLock;

type Icon = (i32, &'static [u8]);
type Icons = [Icon; 3];

const SIZES: [i32; 3] = [16, 22, 24];
pub(crate) const TURN_FRAMES: usize = 15;
const VARIANTS: usize = 1 + TURN_FRAMES;
const STATES: usize = 1 + NotificationKind::ALL.len();
const STATE_BYTES: usize = (16 * 16 + 22 * 22 + 24 * 24) * 4;
const RGBA: &[u8; VARIANTS * STATES * STATE_BYTES] =
    include_bytes!("../../assets/tray/tray-icons.rgba");

static ICONS: LazyLock<[Icons; VARIANTS * STATES]> = LazyLock::new(|| {
    let mut offset = 0;
    std::array::from_fn(|_| {
        SIZES.map(|size| {
            let count = (size * size * 4) as usize;
            let pixels = &RGBA[offset..offset + count];
            offset += count;
            (size, pixels)
        })
    })
});

pub(crate) fn icons(
    pending: Option<NotificationKind>,
    active_frame: Option<usize>,
) -> &'static [Icon] {
    let theme = active_frame.map_or(0, |frame| 1 + frame % TURN_FRAMES);
    &ICONS[theme * STATES + pending.map_or(0, |kind| 1 + kind.index())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn started_has_a_distinct_violet_indicator_at_all_panel_sizes() {
        let started = icons(Some(NotificationKind::Started), None);
        for (index, (_, pixels)) in started.iter().enumerate() {
            assert!(pixels.as_chunks::<4>().0.contains(&[0xb6, 0x97, 0xe5, 255]));
            for kind in NotificationKind::ALL
                .into_iter()
                .filter(|kind| *kind != NotificationKind::Started)
            {
                assert_ne!(*pixels, icons(Some(kind), None)[index].1);
            }
        }
    }

    #[test]
    fn the_turn_keeps_the_whole_arrow_centered_and_notices_visible() {
        let base = icons(None, Some(0));
        for (index, &(size, original)) in base.iter().enumerate() {
            let n = size as usize;
            let mut arrow = Vec::new();
            let (mut mass, mut x_moment, mut y_moment) = (0, 0, 0);
            for (pixel, rgba) in original.as_chunks::<4>().0.iter().enumerate() {
                // Measure the central disc in half-pixel units. It contains
                // the whole arrow, and remains clear of the moving ring.
                let x = 2 * (pixel % n) as i32 + 1 - size;
                let y = 2 * (pixel / n) as i32 + 1 - size;
                if x * x + y * y <= (size / 2).pow(2) {
                    let alpha = i32::from(rgba[3]);
                    arrow.push(pixel);
                    mass += alpha;
                    x_moment += x * alpha;
                    y_moment += y * alpha;
                }
            }
            assert!(mass > 0);
            // Pixel coverage centers the arrow to within an eighth of a pixel.
            assert!(x_moment.abs() * 4 <= mass && y_moment.abs() * 4 <= mass);
            for frame in 0..TURN_FRAMES {
                let (_, rotated) = icons(None, Some(frame))[index];
                assert_ne!(icons(None, None)[index].1, rotated);
                if frame != 0 {
                    assert_ne!(original, rotated);
                }
                for pending in
                    std::iter::once(None).chain(NotificationKind::ALL.into_iter().map(Some))
                {
                    let (_, current) = icons(pending, Some(frame))[index];
                    for &pixel in &arrow {
                        let offset = pixel * 4;
                        assert_eq!(
                            original[offset..offset + 4],
                            current[offset..offset + 4],
                            "arrow changed at {size}px in frame {frame} ({pending:?})",
                        );
                    }
                }
                let (_, badged) = icons(Some(NotificationKind::Started), Some(frame))[index];
                assert!(badged.as_chunks::<4>().0.contains(&[0xb6, 0x97, 0xe5, 255]));
            }
        }
        assert_eq!(base, icons(None, Some(TURN_FRAMES)));
    }

    #[test]
    fn every_icon_keeps_a_transparent_border_at_native_size() {
        for (variant, icons) in ICONS.iter().enumerate() {
            for &(size, pixels) in icons {
                let n = size as usize;
                for (pixel, rgba) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (pixel % n, pixel / n);
                    if x == 0 || y == 0 || x == n - 1 || y == n - 1 {
                        assert_eq!(rgba[3], 0, "variant {variant}, {size}px at ({x}, {y})");
                    }
                }
            }
        }
    }

    #[test]
    fn state_icons_only_add_pixels_in_the_indicator_corner() {
        for (index, (size, base)) in icons(None, None).iter().enumerate() {
            let size = *size as usize;
            for state in &ICONS[1..STATES] {
                let (other_size, pixels) = state[index];
                assert_eq!(other_size as usize, size);
                let mut adds_pixels = false;
                for (pixel, (old, new)) in base
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(pixels.as_chunks::<4>().0)
                    .enumerate()
                {
                    if old != new {
                        assert_eq!(old[3], 0);
                        assert!(new[3] > 0);
                        assert!(pixel % size >= size / 2 && pixel / size < size / 2);
                        adds_pixels = true;
                    }
                }
                assert!(adds_pixels);
            }
        }
    }
}
