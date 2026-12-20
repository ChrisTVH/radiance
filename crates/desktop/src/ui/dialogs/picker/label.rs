use std::borrow::Cow;

use crate::{app::Message, ui::picker::Layout as PickerLayout};
use iced::{
    Element, Font, Length, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{
        Layout, Widget, layout, mouse, renderer,
        text::{self, Paragraph as _, Renderer as _},
        widget::{Tree, tree},
    },
    alignment,
};
use unicode_segmentation::UnicodeSegmentation;

type Paragraph = <Renderer as text::Renderer>::Paragraph;

#[derive(Clone, Copy)]
struct Metrics {
    size: f32,
    line: f32,
    lines: u8,
}

impl Metrics {
    fn for_layout(layout: PickerLayout) -> Self {
        match layout {
            PickerLayout::List => Self {
                size: 14.0,
                line: 18.0,
                lines: 1,
            },
            PickerLayout::Small => Self {
                size: 12.0,
                line: 13.0,
                lines: 3,
            },
            PickerLayout::Large => Self {
                size: 14.0,
                line: 15.0,
                lines: 3,
            },
        }
    }

    fn height(self) -> f32 {
        self.line * f32::from(self.lines)
    }

    fn style(self, font: Font, width: f32) -> text::Text<(), Font> {
        text::Text {
            content: (),
            // Measure the complete wrapped height before imposing our line cap.
            bounds: Size::new(width, f32::INFINITY),
            size: Pixels(self.size),
            line_height: Pixels(self.line).into(),
            font,
            align_x: if self.lines == 1 {
                text::Alignment::Default
            } else {
                text::Alignment::Center
            },
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: if self.lines == 1 {
                text::Wrapping::None
            } else {
                text::Wrapping::WordOrGlyph
            },
        }
    }
}

pub(super) fn name(label: &str, layout: PickerLayout) -> Element<'_, Message> {
    Element::new(Name {
        label,
        metrics: Metrics::for_layout(layout),
    })
}

struct Name<'a> {
    label: &'a str,
    metrics: Metrics,
}

#[derive(Default)]
struct State {
    source: String,
    paragraph: Paragraph,
    #[cfg(test)]
    shown: String,
}

impl State {
    fn rebuild(&mut self, source: &str, style: text::Text<(), Font>, height: f32) {
        if source == self.source && self.paragraph.compare(style) == text::Difference::None {
            return;
        }
        source.clone_into(&mut self.source);
        let label = display_name(source);
        let (shown, paragraph) = fit_name(&label, style, height);
        self.paragraph = paragraph;
        #[cfg(test)]
        shown.as_ref().clone_into(&mut self.shown);
        #[cfg(not(test))]
        let _ = shown;
    }
}

fn display_name(name: &str) -> Cow<'_, str> {
    const BREAKS: [char; 7] = [
        '\r', '\n', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}',
    ];
    if name.contains(BREAKS) {
        Cow::Owned(name.replace("\r\n", " ").replace(BREAKS, " "))
    } else {
        Cow::Borrowed(name)
    }
}

fn fit_name<'a>(
    label: &'a str,
    style: text::Text<(), Font>,
    height: f32,
) -> (Cow<'a, str>, Paragraph) {
    let width = style.bounds.width;
    let fits = |paragraph: &Paragraph| {
        paragraph.min_width() <= width + 0.01 && paragraph.min_height() <= height + 0.01
    };
    let shape = |value: &str| Paragraph::with_text(style.with_content(value));
    let full = shape(label);
    if fits(&full) {
        return (Cow::Borrowed(label), full);
    }

    const ELLIPSIS: &str = "…";
    let ellipsis = shape(ELLIPSIS);
    if !fits(&ellipsis) {
        return (Cow::Borrowed(""), shape(""));
    }

    // A shape fit is affected by kerning and bidi: each candidate is measured
    // by the renderer, and only extended grapheme boundaries are eligible.
    let ends: Vec<_> = label
        .grapheme_indices(true)
        .map(|(index, _)| index)
        .collect();
    let mut best = (ELLIPSIS.to_owned(), ellipsis);
    let mut candidate = String::with_capacity(label.len() + ELLIPSIS.len());
    let (mut low, mut high) = (1, ends.len());
    while low < high {
        let middle = low + (high - low) / 2;
        candidate.clear();
        candidate.push_str(&label[..ends[middle]]);
        candidate.push_str(ELLIPSIS);
        let paragraph = shape(&candidate);
        if fits(&paragraph) {
            candidate.clone_into(&mut best.0);
            best.1 = paragraph;
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    (Cow::Owned(best.0), best.1)
}

impl Widget<Message, Theme, Renderer> for Name<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.metrics.height()))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = layout::atomic(limits, Length::Fill, Length::Fixed(self.metrics.height()));
        let style = self
            .metrics
            .style(renderer.default_font(), node.size().width);
        tree.state
            .downcast_mut::<State>()
            .rebuild(self.label, style, self.metrics.height());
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
        let paragraph = &tree.state.downcast_ref::<State>().paragraph;
        let origin = bounds.anchor(
            paragraph.min_bounds(),
            paragraph.align_x(),
            paragraph.align_y(),
        );
        renderer.fill_paragraph(paragraph, origin, style.text_color, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{advanced::renderer::Headless, futures::FutureExt};

    fn renderer() -> Renderer {
        <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless software renderer")
    }

    fn measure(label: &str, layout: PickerLayout, width: f32) -> State {
        let renderer = renderer();
        let metrics = Metrics::for_layout(layout);
        let mut widget = name(label, layout);
        let mut tree = Tree::new(widget.as_widget());
        let node = widget.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(width, 140.0)),
        );
        assert_eq!(node.size(), Size::new(width, metrics.height()));
        std::mem::take(tree.state.downcast_mut::<State>())
    }

    #[test]
    fn kit_name_wraps_in_the_large_grid_without_ellipsis() {
        let label = "05_Kit_Ropa-en-liquidacion-y-mas";
        let state = measure(label, PickerLayout::Large, 120.0);
        assert_eq!(state.shown, label);
        assert!((2.0 * 15.0..=3.0 * 15.0).contains(&state.paragraph.min_height()));
    }

    #[test]
    fn unbroken_names_ellipsize_at_a_grapheme_boundary_in_every_layout() {
        let label = "a\u{301}👩‍💻🇩🇴Méz".repeat(50);
        for (layout, width) in [
            (PickerLayout::List, 180.0),
            (PickerLayout::Small, 102.0),
            (PickerLayout::Large, 120.0),
        ] {
            let metrics = Metrics::for_layout(layout);
            let state = measure(&label, layout, width);
            assert_eq!(state.paragraph.min_height(), metrics.height());
            assert!(state.paragraph.min_width() <= width + 0.01);
            let prefix = state.shown.strip_suffix('…').expect("explicit ellipsis");
            assert!(!prefix.is_empty());
            assert!(label.starts_with(prefix));
            assert!(
                label
                    .grapheme_indices(true)
                    .any(|(index, _)| index == prefix.len())
            );
        }
    }

    #[test]
    fn compact_labels_dont_ellipsize_and_filename_separators_stay_visible_as_spaces() {
        let state = measure("Ropa\u{2028}nova.zip", PickerLayout::Small, 102.0);
        assert_eq!(state.shown, "Ropa nova.zip");
        assert!(!state.shown.ends_with('…'));
        assert!(state.paragraph.min_height() <= 3.0 * 13.0);
    }
}
