//! Read-only presentation of a committed URI. The editor retains every byte.
use super::*;
use iced::{
    Event as IcedEvent, Pixels, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        text::{self as advanced_text, Paragraph as _, Renderer as _},
        widget::{Operation, Tree, tree},
    },
    alignment,
    widget::text_input,
};

type Paragraph = <Renderer as advanced_text::Renderer>::Paragraph;
type Editor = text_input::State<Paragraph>;

fn display(uri: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = uri.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || !authority.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
        || uri.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    let host = radiance_http::server_key(uri)?;
    let path = &rest[authority.len()..];
    if !secure {
        // Insecure scheme remains explicit, even in the preview.
        return Some((&uri[..scheme.len() + 3 + authority.len()], path));
    }
    let skip = if host.strip_prefix("www.").is_some_and(|h| h.contains('.'))
        && authority
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("www."))
    {
        4
    } else {
        0
    };
    Some((&authority[skip..], path))
}

pub(super) fn wrap<'a>(
    child: Element<'a, Event>,
    committed: &'a str,
    draft: &'a str,
    colors: Colors,
) -> Element<'a, Event> {
    Element::new(Preview {
        child,
        parts: (committed == draft).then(|| display(committed)).flatten(),
        colors,
    })
}

struct Preview<'a> {
    child: Element<'a, Event>,
    parts: Option<(&'a str, &'a str)>,
    colors: Colors,
}

#[derive(Default)]
struct PreviewState {
    label: Option<(String, String, Paragraph, Paragraph)>,
    height: f32,
}

impl Widget<Event, Theme, Renderer> for Preview<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PreviewState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(PreviewState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, t: &mut Tree) {
        t.diff_children(std::slice::from_ref(&self.child));
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn layout(&mut self, t: &mut Tree, r: &Renderer, l: &layout::Limits) -> layout::Node {
        let node = self.child.as_widget_mut().layout(&mut t.children[0], r, l);
        let state = t.state.downcast_mut::<PreviewState>();
        let height = node
            .children()
            .first()
            .map_or(0., |child| child.size().height);
        if let Some((authority, path)) = self.parts {
            if state.height != height
                || state
                    .label
                    .as_ref()
                    .is_none_or(|(a, p, ..)| a != authority || p != path)
            {
                state.height = height;
                let shape = |content| {
                    Paragraph::with_text(advanced_text::Text {
                        content,
                        bounds: Size::new(f32::INFINITY, height),
                        size: Pixels(14.),
                        line_height: Pixels(height).into(),
                        font: r.default_font(),
                        align_x: alignment::Horizontal::Left.into(),
                        align_y: alignment::Vertical::Center,
                        shaping: advanced_text::Shaping::Advanced,
                        wrapping: advanced_text::Wrapping::None,
                    })
                };
                state.label = Some((
                    authority.to_owned(),
                    path.to_owned(),
                    shape(authority),
                    shape(path),
                ));
            }
        } else {
            state.label = None;
        }
        node
    }
    fn operate(&mut self, t: &mut Tree, l: Layout<'_>, r: &Renderer, op: &mut dyn Operation) {
        self.child
            .as_widget_mut()
            .operate(&mut t.children[0], l, r, op);
    }
    fn update(
        &mut self,
        t: &mut Tree,
        e: &IcedEvent,
        l: Layout<'_>,
        c: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        s: &mut Shell<'_, Event>,
        v: &Rectangle,
    ) {
        self.child
            .as_widget_mut()
            .update(&mut t.children[0], e, l, c, r, clipboard, s, v);
    }
    fn draw(
        &self,
        t: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        l: Layout<'_>,
        c: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child
            .as_widget()
            .draw(&t.children[0], r, theme, style, l, c, viewport);
        let Some(parts) = self.parts else {
            return;
        };
        if t.children[0].state.downcast_ref::<Editor>().is_focused() {
            return;
        }
        // If a redraw happens before relayout, never display a stale authority.
        let Some((a, p, authority, path)) = t
            .state
            .downcast_ref::<PreviewState>()
            .label
            .as_ref()
            .filter(|(a, p, ..)| (a.as_str(), p.as_str()) == parts)
        else {
            return;
        };
        debug_assert_eq!((a.as_str(), p.as_str()), parts);
        let Some(area) = l.children().next().map(|child| child.bounds()) else {
            return;
        };
        let Some(clip) = area.intersection(viewport) else {
            return;
        };
        r.with_layer(clip, |r| {
            r.fill_quad(
                renderer::Quad {
                    bounds: clip,
                    ..Default::default()
                },
                color(self.colors.background),
            );
            // Iced positions paragraphs at the upper-left of their measured
            // bounds, not their center. Anchor exactly like TextInput::draw.
            let origin = |paragraph: &Paragraph| {
                area.anchor(paragraph.min_bounds(), Alignment::Start, Alignment::Center)
            };
            r.fill_paragraph(authority, origin(authority), color(self.colors.text), clip);
            r.fill_paragraph(
                path,
                origin(path) + Vector::new(authority.min_width(), 0.),
                color(self.colors.muted),
                clip,
            );
        });
    }
    fn mouse_interaction(
        &self,
        t: &Tree,
        l: Layout<'_>,
        c: mouse::Cursor,
        v: &Rectangle,
        r: &Renderer,
    ) -> mouse::Interaction {
        self.child
            .as_widget()
            .mouse_interaction(&t.children[0], l, c, v, r)
    }
    fn overlay<'a>(
        &'a mut self,
        t: &'a mut Tree,
        l: Layout<'a>,
        r: &Renderer,
        v: &Rectangle,
        tr: Vector,
    ) -> Option<overlay::Element<'a, Event, Theme, Renderer>> {
        self.child
            .as_widget_mut()
            .overlay(&mut t.children[0], l, r, v, tr)
    }
}

#[cfg(test)]
mod tests {
    use super::display;

    #[test]
    fn unfocused_preview_draws_both_authority_and_path_inside_the_editor_baseline() {
        use super::*;
        use iced::{
            Color, Font,
            advanced::renderer::{Headless, Style},
            futures::FutureExt,
            widget::text_input,
        };

        let mut r = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .unwrap();
        let uri = "https://example.test/Example";
        let colors = Colors {
            text: [255, 0, 0],
            muted: [0, 255, 0],
            background: [0, 0, 0],
            ..*radiance_desktop::theme::Appearance::Dark.colors()
        };
        let mut e = wrap(
            text_input("", uri)
                .size(14)
                .line_height(Pixels(18.))
                .padding([8, 8])
                .into(),
            uri,
            uri,
            colors,
        );
        let mut t = Tree::new(e.as_widget());
        let viewport = Rectangle::with_size(Size::new(320., 80.));
        let node = e.as_widget_mut().layout(
            &mut t,
            &r,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let l = Layout::new(&node);
        let area = l.children().next().unwrap().bounds();
        r.reset(viewport);
        e.as_widget().draw(
            &t,
            &mut r,
            &Theme::Dark,
            &Style {
                text_color: Color::WHITE,
            },
            l,
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let rgba = r.screenshot(Size::new(320u32, 80u32), 1., Color::TRANSPARENT);
        for channel in [0, 1] {
            let (mut top, mut bottom) = (u32::MAX, 0);
            for (i, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
                if pixel[channel] > 140 && pixel[1 - channel] < 45 && pixel[2] < 45 {
                    let y = i as u32 / viewport.width as u32;
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            assert!(
                top < bottom && bottom - top >= 7,
                "clipped preview channel {channel}: {top}..{bottom}"
            );
            assert!(top as f32 >= area.y && (bottom as f32) < area.y + area.height);
            assert!(((top + bottom) as f32 / 2. - area.center_y()).abs() <= 4.);
        }
    }

    #[test]
    fn committed_http_address_preview_never_hides_an_insecure_or_ambiguous_authority() {
        assert_eq!(
            display("https://www.example.test:8443/a?b#c"),
            Some(("example.test:8443", "/a?b#c"))
        );
        assert_eq!(
            display("http://www.example.test/path"),
            Some(("http://www.example.test", "/path"))
        );
        assert_eq!(display("https://[::1]:8080/"), Some(("[::1]:8080", "/")));
        for url in [
            "https://trusted.test@other.test/path",
            "https://trusted.test\\@other.test/path",
            "https://exa%6dple.test/",
            "https://例子.test/",
            "https://example.test/a\u{202e}b",
            "file:///etc/passwd",
            "https://./file",
        ] {
            assert!(display(url).is_none(), "{url}");
        }
    }
}
