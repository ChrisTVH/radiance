use iced::window::{Icon, icon};

const SIDE: u32 = 128;

// From the desktop crate, render at 4× then downsample for antialiased alpha edges:
// magick -background none -density 384 assets/branding/radiance.svg -colorspace sRGB
// -alpha on -filter Box -resize 128x128 -depth 8 RGBA:assets/branding/radiance.rgba
const PIXELS: &[u8; SIDE as usize * SIDE as usize * 4] =
    include_bytes!("../../assets/branding/radiance.rgba");

pub fn app_icon() -> Icon {
    icon::from_rgba(PIXELS.to_vec(), SIDE, SIDE)
        .expect("the embedded Radiance icon has a compile-time checked length")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_has_transparent_corners_and_an_opaque_accent() {
        let (pixels, size) = app_icon().into_raw();
        assert_eq!((size.width, size.height), (128, 128));
        let pixel = |x, y| {
            let offset = (y * SIDE as usize + x) * 4;
            &pixels[offset..offset + 4]
        };
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(2, 2)[3], 0);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|rgba| (1..255).contains(&rgba[3]))
        );
        assert_eq!(pixel(14, 14), &[0x1e, 0x18, 0x1c, 255]);
        assert_eq!(pixel(1, 64), &[0x1e, 0x18, 0x1c, 255]);
        assert_eq!(pixel(64, 5), &[0x1e, 0x18, 0x1c, 255]);
        assert_eq!(pixel(36, 80), &[0x8b, 0xb0, 0xc0, 255]);
        assert_eq!(pixel(64, 113), &[0x1e, 0x18, 0x1c, 255]);
    }
}
