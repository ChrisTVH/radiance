use iced::{
    Alignment, Font, Pixels,
    widget::{Text, pick_list, text},
};

pub(crate) const BYTES: &[u8] = include_bytes!("../../../assets/file-picker/picker-icons.ttf");
const FONT: Font = Font::with_name("Radiance Explorer Icons");

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Glyph {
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
    LinkAdd,
    AllDownloads,
    Unfinished,
    Finished,
    AllTypes,
    Archive,
    Document,
    Music,
    Program,
    Video,
    Other,
    // The native browser action is available only with the Linux browser feature.
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Browser,
    Search,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    BrowserPlus,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Expand,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Restore,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Sidebar,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Globe,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    Layers,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    ShieldCheck,
    #[cfg_attr(not(all(feature = "browser", target_os = "linux")), allow(dead_code))]
    PointerDown,
}

impl Glyph {
    const fn code(self) -> char {
        // Keep the order in sync with the font's contiguous private-use glyphs.
        char::from_u32(0xe600 + self as u32).expect("valid private-use glyph")
    }

    pub(crate) fn text(self, size: f32) -> Text<'static> {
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

pub(crate) fn search_icon() -> iced::widget::text_input::Icon<Font> {
    iced::widget::text_input::Icon {
        font: FONT,
        code_point: Glyph::Search.code(),
        size: Some(Pixels(16.0)),
        spacing: 5.0,
        side: iced::widget::text_input::Side::Left,
    }
}

pub(in crate::ui) fn handle() -> pick_list::Handle<Font> {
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
        assert_eq!(u16_at(offset + 14), Glyph::PointerDown.code() as u16);
        assert_eq!(u16_at(offset + 20), Glyph::Back.code() as u16);
        assert_eq!(
            BYTES.as_chunks::<4>().0.iter().fold(0u32, |sum, chunk| {
                sum.wrapping_add(u32::from_be_bytes(*chunk))
            }),
            0xb1b0afba
        );
    }
    #[test]
    fn all_icons_have_safe_margins_at_their_actual_control_sizes() {
        use crate::app::Message;
        use iced::{
            Color, Element, Length, Rectangle, Renderer, Size, Theme,
            advanced::{
                Layout, Renderer as _, layout, mouse,
                renderer::{Headless, Style},
                widget::Tree,
            },
            futures::FutureExt,
            widget::container,
        };
        iced::advanced::graphics::text::font_system()
            .write()
            .expect("font system lock")
            .load_font(std::borrow::Cow::Borrowed(BYTES));
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let glyphs = [
            Glyph::Back,
            Glyph::Forward,
            Glyph::Up,
            Glyph::NewFolder,
            Glyph::List,
            Glyph::Small,
            Glyph::Large,
            Glyph::Folder,
            Glyph::File,
            Glyph::Refresh,
            Glyph::Chevron,
            Glyph::Unchecked,
            Glyph::Checked,
            Glyph::Eye,
            Glyph::Eyelid,
            Glyph::DisclosureDown,
            Glyph::DisclosureUp,
            Glyph::LinkAdd,
            Glyph::AllDownloads,
            Glyph::Unfinished,
            Glyph::Finished,
            Glyph::AllTypes,
            Glyph::Archive,
            Glyph::Document,
            Glyph::Music,
            Glyph::Program,
            Glyph::Video,
            Glyph::Other,
            Glyph::Browser,
            Glyph::Search,
            Glyph::BrowserPlus,
            Glyph::Expand,
            Glyph::Restore,
            Glyph::Sidebar,
            Glyph::Globe,
            Glyph::Layers,
            Glyph::ShieldCheck,
            Glyph::PointerDown,
        ];
        const SIDE: u32 = 32;
        let viewport = Rectangle::with_size(Size::new(SIDE as f32, SIDE as f32));
        let limits = layout::Limits::new(Size::ZERO, viewport.size());
        for size in [14.0, 16.0, 19.0, 20.0, 22.0, 24.0] {
            for glyph in glyphs {
                let mut element: Element<'static, Message> =
                    container(glyph.text(size)).center(Length::Fill).into();
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let node = widget.layout(&mut tree, &renderer, &limits);
                renderer.reset(viewport);
                widget.draw(
                    &tree,
                    &mut renderer,
                    &Theme::Dark,
                    &Style {
                        text_color: Color::WHITE,
                    },
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &viewport,
                );
                let pixels = renderer.screenshot(Size::new(SIDE, SIDE), 1.0, Color::TRANSPARENT);
                let mut bounds = (SIDE, SIDE, 0, 0);
                for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    if pixel[3] > 0 {
                        let x = index as u32 % SIDE;
                        let y = index as u32 / SIDE;
                        bounds.0 = bounds.0.min(x);
                        bounds.1 = bounds.1.min(y);
                        bounds.2 = bounds.2.max(x);
                        bounds.3 = bounds.3.max(y);
                    }
                }
                assert!(
                    bounds.0 < bounds.2 && bounds.1 < bounds.3,
                    "empty glyph {}",
                    glyph.code()
                );
                let margin = (SIDE - size as u32) / 2;
                assert!(
                    bounds.0 >= margin
                        && bounds.1 >= margin
                        && bounds.2 < SIDE - margin
                        && bounds.3 < SIDE - margin,
                    "clipped glyph {} at size {size}: {bounds:?}",
                    glyph.code()
                );
            }
        }
    }
}
