use crate::{
    app::Message,
    color,
    ui::views::{HEADING, control_style},
};
use iced::{
    Border, Color, Element, Event, Length, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, operation::Focusable, tree},
    },
    keyboard,
    widget::{Button, button, container, text},
};
use radiance_desktop::{i18n::Catalog, theme::Colors};

pub(super) fn back_button(
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    focusable_button(
        button(
            text(catalog.settings_back)
                .font(HEADING)
                .size(if compact { 16 } else { 32 })
                .line_height(Pixels(if compact { 22.0 } else { 39.0 }))
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([3, 10])
        .style(move |_, state| control_style(colors, state, false))
        .on_press(Message::CloseAdd),
        Some(Message::CloseAdd),
        colors,
    )
}

pub(super) fn step_button(
    label: &'static str,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    focusable_button(
        button(text(label).size(19))
            .padding([2, 9])
            .height(29)
            .style(move |_, state| control_style(colors, state, false))
            .on_press_maybe(action.clone()),
        action,
        colors,
    )
}

pub(in crate::ui::dialogs) fn focusable_button(
    child: Button<'static, Message>,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    Element::new(FocusButton {
        child: child.into(),
        action,
        outline: color(colors.bar),
    })
}

struct FocusButton {
    child: Element<'static, Message>,
    action: Option<Message>,
    outline: Color,
}

#[derive(Default)]
struct FocusState(bool);

impl Focusable for FocusState {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}

impl Widget<Message, Theme, Renderer> for FocusButton {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<FocusState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(FocusState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
        if self.action.is_none() {
            tree.state.downcast_mut::<FocusState>().unfocus();
        }
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.action.is_some() {
            operation.focusable(
                None,
                layout.bounds(),
                tree.state.downcast_mut::<FocusState>(),
            );
        }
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
        if !shell.is_event_captured()
            && tree.state.downcast_ref::<FocusState>().is_focused()
            && viewport.intersects(&layout.bounds())
            && let Some(action) = &self.action
            && matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
                    repeat: false, modifiers, ..
                }) if modifiers.is_empty()
            )
        {
            shell.capture_event();
            shell.publish(action.clone());
            return;
        }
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
        if tree.state.downcast_ref::<FocusState>().is_focused() {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: Border {
                        color: self.outline,
                        width: 1.0,
                        ..Border::default()
                    },
                    snap: true,
                    ..renderer::Quad::default()
                },
                Color::TRANSPARENT,
            );
        }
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
}

pub(super) fn heading(value: &'static str) -> iced::widget::Text<'static> {
    text(value).font(HEADING).size(24).line_height(Pixels(31.0))
}

pub(super) fn label(value: &'static str) -> iced::widget::Text<'static> {
    text(value).size(14).line_height(Pixels(20.0))
}

pub(super) fn choice(
    label: &'static str,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(label).size(21).line_height(Pixels(26.0))).center_y(35))
        .width(Length::Fill)
        .padding([0, 15])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

pub(super) fn item(
    value: impl Into<String>,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(value.into()).size(13).line_height(Pixels(18.0))).center_y(27))
        .padding([0, 9])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}
