use super::notifications::NotificationKind;
use std::sync::LazyLock;

type Icon = (i32, &'static [u8]);
type Icons = [Icon; 3];

const SIZES: [i32; 3] = [16, 22, 24];
const RGBA: &[u8; 26_320] = include_bytes!("../../assets/tray-icons.rgba");

static ICONS: LazyLock<[Icons; 5]> = LazyLock::new(|| {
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

pub(crate) fn icons(pending: Option<NotificationKind>) -> &'static [Icon] {
    &ICONS[pending.map_or(0, |kind| 1 + kind.index())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_icons_only_add_pixels_in_the_indicator_corner() {
        for (index, (size, base)) in icons(None).iter().enumerate() {
            let size = *size as usize;
            for state in &ICONS[1..] {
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
