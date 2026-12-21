use iced::{
    Alignment, Font, Pixels,
    widget::{Text, pick_list, text},
};

pub(crate) const BYTES: &[u8] = include_bytes!("../../../assets/file-picker/picker-icons.ttf");
const FONT: Font = Font::with_name("Radiance Explorer Icons");

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Glyph {
    Back,
    Forward,
    Up,
    NewFolder,
    List,
    Small,
    Large,
    Folder,
    File,
    Refresh,
    Chevron,
    Unchecked,
    Checked,
    Eye,
    Eyelid,
    DisclosureDown,
    DisclosureUp,
}

impl Glyph {
    const fn code(self) -> char {
        // Keep the order in sync with the font's contiguous private-use glyphs.
        char::from_u32(0xe600 + self as u32).expect("valid private-use glyph")
    }

    pub(super) fn text(self, size: f32) -> Text<'static> {
        text(self.code().to_string())
            .font(FONT)
            .size(size)
            .line_height(Pixels(size))
            .wrapping(text::Wrapping::None)
    }
}

/// One fixed slot and one mirrored vector outline for both disclosure states.
pub(super) fn disclosure(expanded: bool) -> Text<'static> {
    let glyph = if expanded {
        Glyph::DisclosureUp
    } else {
        Glyph::DisclosureDown
    };
    glyph
        .text(16.0)
        .width(24)
        .height(24)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
}

pub(super) fn handle() -> pick_list::Handle<Font> {
    pick_list::Handle::Static(pick_list::Icon {
        font: FONT,
        code_point: Glyph::Chevron.code(),
        size: Some(Pixels(14.0)),
        line_height: text::LineHeight::Absolute(Pixels(14.0)),
        shaping: text::Shaping::Basic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_font_covers_the_contiguous_icon_range() {
        fn u16_at(index: usize) -> u16 {
            u16::from_be_bytes(BYTES[index..index + 2].try_into().unwrap())
        }

        let cmap = BYTES[12..]
            .as_chunks::<16>()
            .0
            .iter()
            .take(usize::from(u16_at(4)))
            .find(|entry| &entry[..4] == b"cmap")
            .unwrap();
        let offset = u32::from_be_bytes(cmap[8..12].try_into().unwrap()) as usize + 12;
        assert_eq!(u16_at(offset), 4); // BMP segment mapping.
        assert_eq!(u16_at(offset + 14), Glyph::DisclosureUp.code() as u16);
        assert_eq!(u16_at(offset + 20), Glyph::Back.code() as u16);
        assert_eq!(
            BYTES.as_chunks::<4>().0.iter().fold(0u32, |sum, chunk| {
                sum.wrapping_add(u32::from_be_bytes(*chunk))
            }),
            0xb1b0afba
        );
    }
}
