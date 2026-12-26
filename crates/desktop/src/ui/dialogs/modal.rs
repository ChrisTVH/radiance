//! Modal frames and scrollable body or footer layout.

use crate::{
    app::Message,
    color,
    ui::{
        interaction::{Role, Semantic, describe},
        style::control_border,
        views::flat_scrollbar,
    },
};
use iced::{
    Color, Element, Length,
    widget::{column, container, scrollable},
};
use radiance_desktop::theme::Colors;

pub(super) fn modal<'a>(
    form: Element<'a, Message>,
    colors: Colors,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    modal_with_width(form, colors, 570, dialog)
}

pub(super) fn modal_with_width<'a>(
    form: Element<'a, Message>,
    colors: Colors,
    width: u16,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    modal_panel(
        scrollable(form)
            .spacing(4)
            .style(flat_scrollbar(colors))
            .into(),
        colors,
        width,
        dialog,
    )
}

/// Reserve room for the modal actions before laying out the scrollable body.
pub(super) fn modal_with_footer<'a>(
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
    colors: Colors,
    width: u16,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    modal_panel(
        container(
            column![
                scrollable(body)
                    .height(Length::Fill)
                    .spacing(4)
                    .style(flat_scrollbar(colors)),
                footer
            ]
            .spacing(8),
        )
        .max_height(560)
        .into(),
        colors,
        width,
        dialog,
    )
}

pub(super) fn modal_panel<'a>(
    content: Element<'a, Message>,
    colors: Colors,
    width: u16,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    modal_panel_with_insets(content, colors, width, 22, 16, dialog)
}

pub(super) fn modal_panel_with_insets<'a>(
    content: Element<'a, Message>,
    colors: Colors,
    width: u16,
    panel_padding: u16,
    window_padding: u16,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    let panel = container(content)
        .padding(panel_padding)
        .width(Length::Fill)
        .max_width(f32::from(width))
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: control_border(color(colors.rule), 1.0),
            snap: true,
            ..container::Style::default()
        });

    container(dialog_panel(panel, dialog))
        .center(Length::Fill)
        .padding(window_padding)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}

pub(super) fn picker_modal<'a>(
    form: Element<'a, Message>,
    colors: Colors,
    dialog: (&'static str, &str),
) -> Element<'a, Message> {
    let panel = container(form)
        .padding(18)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_width(960)
        .max_height(640)
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: control_border(color(colors.rule), 1.0),
            snap: true,
            ..container::Style::default()
        });
    container(dialog_panel(panel, dialog))
        .center(Length::Fill)
        .padding(16)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}

/// Describe only the dialog's panel, not its opaque full-window backdrop.
pub(super) fn dialog_panel<'a>(
    panel: impl Into<Element<'a, Message>>,
    (id, name): (&'static str, &str),
) -> Element<'a, Message> {
    describe(panel, Semantic::new(id, Role::Dialog, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            Layout, layout,
            renderer::Headless,
            widget::{Id, Operation, Tree},
        },
        futures::FutureExt,
        widget::{stack, text},
    };
    use radiance_desktop::theme::Appearance;

    #[derive(Default)]
    struct Dialogs(Vec<(Semantic, Rectangle)>);

    impl Operation for Dialogs {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, payload: &mut dyn std::any::Any) {
            if let Some(semantic) = payload.downcast_ref::<Semantic>()
                && semantic.role == Role::Dialog
            {
                self.0.push((semantic.clone(), bounds));
            }
        }
    }

    #[test]
    fn only_visible_dialog_panel_is_described_not_backdrop_or_lower_modal() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let colors = *Appearance::Dark.colors();
        let mut root: Element<'_, Message> = stack![
            crate::ui::dialogs::background(
                modal(text("Lower").into(), colors, ("lower", "Lower")),
                true
            ),
            modal_panel(text("Upper").into(), colors, 280, ("upper", "Upper")),
        ]
        .into();
        let mut tree = Tree::new(root.as_widget());
        let widget = root.as_widget_mut();
        let size = Size::new(680.0, 400.0);
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let mut result = Dialogs::default();
        widget.operate(&mut tree, Layout::new(&node), &renderer, &mut result);
        assert_eq!(result.0.len(), 1);
        let (semantic, bounds) = &result.0[0];
        assert_eq!(semantic.id, Id::new("upper"));
        assert_eq!(semantic.name, "Upper");
        assert!(bounds.width <= 280.0 && bounds.width < size.width);
        assert!(bounds.height < size.height && bounds.height > 0.0);
    }
}
