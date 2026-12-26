use super::flat_input;
use crate::{app::Message, color};
use iced::{
    Alignment, Color, Element, Event, Length, Pixels, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        text::{self, Paragraph as _, Renderer as _},
        widget::{Operation, Tree, tree},
    },
    alignment, overlay,
    time::{Duration, Instant},
    widget::text_input,
};
use radiance_desktop::{i18n::Language, theme::Colors};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

const SPEED: f32 = 42.0;
const END_PAUSE: f32 = 2.0;
type Paragraph = <Renderer as text::Renderer>::Paragraph;

pub(super) fn destination_input<'a>(
    placeholder: &str,
    value: &str,
    submit: Option<Message>,
    language: &Language,
    colors: Colors,
) -> Element<'a, Message> {
    crate::ui::interaction::describe(
        super::editable_text(
            Element::new(Marquee {
                child: flat_input("", value, colors)
                    .id(super::DESTINATION_FIELD)
                    .on_input(Message::DestinationChanged)
                    .on_submit_maybe(submit)
                    .into(),
                label: if value.is_empty() { placeholder } else { value }.to_owned(),
                is_placeholder: value.is_empty(),
                colors,
            }),
            value,
            language.catalog(),
            colors,
        ),
        crate::ui::interaction::Semantic::new(
            super::DESTINATION_FIELD,
            crate::ui::interaction::Role::TextInput,
            placeholder,
        ),
    )
}

pub(crate) const HISTORY_CELL_HEIGHT: f32 = 18.0;
const CELL_TEXT_SIZE: f32 = 13.0;

pub(crate) fn history_cell(value: Arc<str>) -> Element<'static, Message> {
    Element::new(HistoryCell {
        value,
        size: CELL_TEXT_SIZE,
        height: HISTORY_CELL_HEIGHT,
        ink: None,
    })
}

pub(crate) fn history_cell_text(value: &str) -> Arc<str> {
    Arc::from(single_line(value.to_owned()))
}

pub(crate) fn ellipsized_label(
    value: impl Into<String>,
    size: f32,
    height: f32,
    ink: Option<Color>,
) -> Element<'static, Message> {
    Element::new(HistoryCell {
        value: Arc::from(single_line(value.into())),
        size,
        height,
        ink,
    })
}

struct HistoryCell {
    value: Arc<str>,
    size: f32,
    height: f32,
    ink: Option<Color>,
}

fn single_line(value: String) -> String {
    const BREAKS: [char; 7] = [
        '\r', '\n', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}',
    ];
    if value.contains(BREAKS) {
        value.replace("\r\n", " ").replace(BREAKS, " ")
    } else {
        value
    }
}

impl Widget<Message, Theme, Renderer> for HistoryCell {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Self>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Line::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = layout::atomic(limits, Length::Fill, Length::Fixed(self.height));
        tree.state.downcast_mut::<Line>().measure(
            &self.value,
            renderer,
            node.size(),
            Pixels(self.size),
        );
        node
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let line = tree.state.downcast_ref::<Line>();
        // The paragraph already receives the cell/viewport clip. A separate
        // renderer layer would rebuild the software clip mask for every cell.
        line.draw(
            renderer,
            bounds,
            clip,
            self.ink.unwrap_or(style.text_color),
            None,
        );
    }
}

struct Marquee<'a> {
    child: Element<'a, Message>,
    label: String,
    is_placeholder: bool,
    colors: Colors,
}

#[derive(Default)]
struct Line {
    full: text::paragraph::Plain<Paragraph>,
    short: Paragraph,
    previous_width: Option<f32>,
}

impl Line {
    fn measure(&mut self, label: &str, renderer: &Renderer, area: Size, size: Pixels) {
        let style = text::Text {
            content: label,
            bounds: Size::new(f32::INFINITY, area.height),
            size,
            line_height: Pixels(area.height).into(),
            font: renderer.default_font(),
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        };
        let changed = self.full.update(style);
        if changed || self.previous_width != Some(area.width) {
            self.short = if self.overflows(area.width) {
                ellipsize(style, area.width)
            } else {
                Paragraph::default()
            };
            self.previous_width = Some(area.width);
        }
    }

    fn overflows(&self, width: f32) -> bool {
        width > 0.0 && self.full.raw().min_width() > width
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        clip: Rectangle,
        ink: Color,
        offset: Option<f32>,
    ) {
        let full = self.full.raw();
        let origin = |paragraph: &Paragraph| {
            bounds.anchor(paragraph.min_bounds(), Alignment::Start, Alignment::Center)
        };
        if !self.overflows(bounds.width) {
            renderer.fill_paragraph(full, origin(full), ink, clip);
        } else if let Some(offset) = offset {
            let point = origin(full) - Vector::new(offset, 0.0);
            renderer.fill_paragraph(full, point, ink, clip);
        } else {
            renderer.fill_paragraph(&self.short, origin(&self.short), ink, clip);
        }
    }
}

#[derive(Default)]
struct State {
    line: Line,
    hover_start: Option<Instant>,
    offset: f32,
}

impl State {
    fn update_motion(
        &mut self,
        hover: bool,
        width: f32,
        event: &Event,
        shell: &mut Shell<'_, Message>,
    ) {
        if hover && !matches!(event, Event::Window(iced::window::Event::Unfocused)) {
            if let Event::Window(iced::window::Event::RedrawRequested(now)) = event {
                let start = *self.hover_start.get_or_insert(*now);
                let (offset, pause_remaining) = bounce_frame(
                    now.saturating_duration_since(start).as_secs_f32(),
                    self.line.full.raw().min_width() - width,
                );
                self.offset = offset;
                if pause_remaining > 0.0 {
                    shell.request_redraw_at(*now + Duration::from_secs_f32(pause_remaining));
                } else {
                    shell.request_redraw();
                }
            } else if self.hover_start.is_none() {
                shell.request_redraw();
            }
        } else if self.hover_start.take().is_some() {
            self.offset = 0.0;
            shell.request_redraw();
        }
    }
}

impl Widget<Message, Theme, Renderer> for Marquee<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(self.child.as_widget());
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.state.downcast_mut::<State>().line.measure(
            &self.label,
            renderer,
            node.children()[0].size(),
            renderer.default_size(),
        );
        node
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        let focused = tree.children[0]
            .state
            .downcast_ref::<text_input::State<Paragraph>>()
            .is_focused();
        let width = layout
            .children()
            .next()
            .map_or(0.0, |child| child.bounds().width);
        let state = tree.state.downcast_mut::<State>();
        let hover = !focused
            && state.line.overflows(width)
            && layout
                .bounds()
                .intersection(viewport)
                .is_some_and(|visible| cursor.is_over(visible));
        state.update_motion(hover, width, event, shell);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let focused = tree.children[0]
            .state
            .downcast_ref::<text_input::State<Paragraph>>()
            .is_focused();
        if focused && !self.is_placeholder {
            return;
        }

        let Some(text_box) = layout.children().next().map(|child| child.bounds()) else {
            return;
        };
        let Some(clip) = text_box.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        if !self.is_placeholder && !state.line.overflows(text_box.width) {
            return;
        }
        let ink = color(if self.is_placeholder {
            self.colors.muted
        } else {
            self.colors.text
        });
        renderer.with_layer(clip, |renderer| {
            if !self.is_placeholder {
                // Hide the native clipped value only in the text area and only while unfocused.
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: clip,
                        ..renderer::Quad::default()
                    },
                    color(self.colors.background),
                );
            }
            state.line.draw(
                renderer,
                text_box,
                clip,
                ink,
                (!focused && cursor.is_over(layout.bounds()) && state.hover_start.is_some())
                    .then_some(state.offset),
            );
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

fn ellipsize(style: text::Text<&str, iced::Font>, width: f32) -> Paragraph {
    let mut endpoints: Vec<_> = style
        .content
        .grapheme_indices(true)
        .map(|(end, _)| end)
        .collect();
    endpoints.push(style.content.len());

    // Measure shaped runs rather than counting characters (wide and narrow glyphs differ).
    let mut selected = Paragraph::default();
    let (mut lo, mut hi) = (0, endpoints.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let candidate = format!("{}…", style.content[..endpoints[mid]].trim_end());
        let paragraph = Paragraph::with_text(text::Text {
            content: candidate.as_str(),
            ..style
        });
        if paragraph.min_width() <= width {
            selected = paragraph;
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    selected
}

// Return the position plus the remaining hold time, if at either edge.
fn bounce_frame(elapsed_seconds: f32, travel: f32) -> (f32, f32) {
    if travel <= 0.0 {
        return (0.0, 0.0);
    }
    let leg = END_PAUSE + travel / SPEED;
    // Begin with the outbound motion; subsequent arrivals still hold at both edges.
    let phase = (elapsed_seconds + END_PAUSE).rem_euclid(2.0 * leg);
    let (inbound, time) = if phase < leg {
        (false, phase)
    } else {
        (true, phase - leg)
    };
    let distance = ((time - END_PAUSE) * SPEED).clamp(0.0, travel);
    let offset = if inbound { travel - distance } else { distance };
    (offset, (END_PAUSE - time).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_cell_preserves_clipping_without_its_own_layer() {
        use iced::{Font, advanced::renderer::Headless, futures::FutureExt};
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let mut element = history_cell("informe de descarga con nombre largo.zip".into());
        let widget = element.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let size = Size::new(136, 22);
        let logical = Size::new(136.0, 22.0);
        let layout = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, logical),
        );
        let viewport = Rectangle {
            x: 12.0,
            y: 3.0,
            width: 47.0,
            height: 14.0,
        };
        let paint = |renderer: &mut Renderer| {
            widget.draw(
                &tree,
                renderer,
                &Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                Layout::new(&layout),
                mouse::Cursor::Unavailable,
                &viewport,
            );
        };
        renderer.reset(Rectangle::with_size(logical));
        paint(&mut renderer);
        let direct = renderer.screenshot(size, 1.0, Color::BLACK);
        renderer.reset(Rectangle::with_size(logical));
        renderer.with_layer(viewport, paint);
        let isolated = renderer.screenshot(size, 1.0, Color::BLACK);
        assert!(
            direct
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| *p != [0, 0, 0, 255])
        );
        assert_eq!(direct, isolated);
    }

    #[test]
    fn a_history_cell_display_stays_on_one_line_without_losing_unicode() {
        assert_eq!(
            single_line("álbum\r\nCafé\u{2028}東京.txt".into()),
            "álbum Café 東京.txt"
        );
        assert_eq!(single_line(String::new()), "");
    }

    #[test]
    fn the_marquee_starts_immediately_and_pauses_on_arrival_at_both_edges() {
        let travel = 42.0;
        assert_eq!(bounce_frame(0.0, travel), (0.0, 0.0));
        assert_eq!(bounce_frame(0.5, travel), (21.0, 0.0));
        assert_eq!(bounce_frame(1.0, travel), (42.0, 2.0));
        assert_eq!(bounce_frame(2.5, travel), (42.0, 0.5));
        assert_eq!(bounce_frame(3.5, travel), (21.0, 0.0));
        assert_eq!(bounce_frame(4.0, travel), (0.0, 2.0));
        assert_eq!(bounce_frame(5.5, travel), (0.0, 0.5));
        assert_eq!(bounce_frame(6.5, travel), (21.0, 0.0));
        for step in 0..5000 {
            let (offset, hold) = bounce_frame(step as f32 / 73.0, travel);
            assert!((0.0..=travel).contains(&offset));
            assert!((0.0..=END_PAUSE).contains(&hold));
        }
        assert_eq!(bounce_frame(8.0, 0.0), (0.0, 0.0));
        assert_eq!(bounce_frame(8.0, -5.0), (0.0, 0.0));
    }
}
