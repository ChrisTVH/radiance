//! Route configurable accelerators only while the Iced browser chrome owns input.
use super::*;
use iced::{
    Event as IcedEvent, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{Id, Operation, Tree, operation::Focusable, tree},
    },
    keyboard, mouse, touch,
};

pub(super) fn wrap<'a, M: 'a>(
    body: Element<'a, M>,
    v: View<'a>,
    native: bool,
    menu: bool,
    emit: fn(Event) -> M,
) -> Element<'a, M> {
    Element::new(Scope {
        body,
        v,
        native,
        menu,
        emit,
    })
}
struct Scope<'a, M> {
    body: Element<'a, M>,
    v: View<'a>,
    native: bool,
    menu: bool,
    emit: fn(Event) -> M,
}
#[derive(Default)]
struct Focus {
    inside: bool,
    alt_graph: bool,
}
pub(in crate::host) const PAGE: &str = "radiance-browser-page-slot";
#[derive(Default)]
struct PageRect(Option<Rectangle>);
impl Operation for PageRect {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self)
    }
    fn container(&mut self, id: Option<&Id>, rect: Rectangle) {
        if id == Some(&Id::new(PAGE)) {
            self.0 = Some(rect);
        }
    }
}
struct FieldFocus(Id, bool);
impl Operation for FieldFocus {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self)
    }
    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, focus: &mut dyn Focusable) {
        if id == Some(&self.0) {
            self.1 = focus.is_focused();
        }
    }
}
impl<M> Widget<M, Theme, Renderer> for Scope<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Focus>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Focus::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.body.as_widget())]
    }
    fn diff(&self, t: &mut Tree) {
        t.diff_children(std::slice::from_ref(&self.body));
    }
    fn size(&self) -> Size<Length> {
        self.body.as_widget().size()
    }
    fn layout(&mut self, t: &mut Tree, r: &Renderer, l: &layout::Limits) -> layout::Node {
        self.body.as_widget_mut().layout(&mut t.children[0], r, l)
    }
    fn operate(&mut self, t: &mut Tree, l: Layout<'_>, r: &Renderer, op: &mut dyn Operation) {
        self.body
            .as_widget_mut()
            .operate(&mut t.children[0], l, r, op);
    }
    fn update(
        &mut self,
        t: &mut Tree,
        event: &IcedEvent,
        l: Layout<'_>,
        cursor: mouse::Cursor,
        r: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let focus = t.state.downcast_mut::<Focus>();
        if let IcedEvent::Window(iced::window::Event::Unfocused) = event {
            *focus = Focus::default();
        }
        let press = match event {
            IcedEvent::Mouse(mouse::Event::ButtonPressed(_)) => cursor.position(),
            IcedEvent::Touch(touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if let Some(p) = press {
            let mut page = PageRect::default();
            if self.native && l.bounds().contains(p) {
                self.body
                    .as_widget_mut()
                    .operate(&mut t.children[0], l, r, &mut page);
            }
            focus.inside =
                l.bounds().contains(p) && (!self.native || page.0.is_some_and(|b| !b.contains(p)));
            if focus.inside
                && !self.v.blocked
                && matches!(
                    event,
                    IcedEvent::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                )
            {
                shell.publish((self.emit)(Event::Anchor(p.x - l.bounds().x)));
            }
        }
        if self.v.blocked
            && matches!(
                event,
                IcedEvent::Mouse(_)
                    | IcedEvent::Touch(_)
                    | IcedEvent::Keyboard(_)
                    | IcedEvent::InputMethod(_)
            )
        {
            focus.inside = false;
            focus.alt_graph = false;
            return;
        }
        if self.menu {
            if let IcedEvent::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event {
                use keyboard::key::Named;
                let message = match key {
                    keyboard::Key::Named(Named::Escape) => Some(Event::Dismiss),
                    keyboard::Key::Named(Named::ArrowDown) => {
                        Some(Event::MenuStep(1, self.v.catalog_available))
                    }
                    keyboard::Key::Named(Named::ArrowUp) => {
                        Some(Event::MenuStep(-1, self.v.catalog_available))
                    }
                    keyboard::Key::Named(Named::Enter | Named::Space) => {
                        Some(Event::MenuChoose(self.v.catalog_available))
                    }
                    _ => None,
                };
                if let Some(message) = message {
                    shell.publish((self.emit)(message));
                }
                shell.capture_event();
                return;
            }
            if matches!(
                event,
                IcedEvent::Mouse(_) | IcedEvent::Touch(_) | IcedEvent::InputMethod(_)
            ) {
                return;
            }
        }
        if let IcedEvent::Keyboard(keyboard::Event::KeyReleased {
            key: keyboard::Key::Named(keyboard::key::Named::AltGraph),
            ..
        }) = event
        {
            focus.alt_graph = false;
        }
        if let IcedEvent::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) = event
        {
            if matches!(key, keyboard::Key::Named(keyboard::key::Named::AltGraph)) {
                focus.alt_graph = true;
            }
            if !focus.alt_graph
                && !shell.is_event_captured()
                && let Some(a) =
                    crate::host::surface::resolve_shortcut(self.v.shortcuts, key, *modifiers)
            {
                let editing = if let Some(id) = self.v.snapshot.active {
                    let mut op = FieldFocus(Id::from(state::input_id(id)), false);
                    self.body
                        .as_widget_mut()
                        .operate(&mut t.children[0], l, r, &mut op);
                    op.1
                } else {
                    false
                };
                if focus.inside || editing {
                    if !repeat {
                        shell.publish((self.emit)(Event::Shortcut(a)));
                    }
                    shell.capture_event();
                    return;
                }
            }
        }
        self.body.as_widget_mut().update(
            &mut t.children[0],
            event,
            l,
            cursor,
            r,
            clipboard,
            shell,
            viewport,
        );
    }
    fn draw(
        &self,
        t: &Tree,
        r: &mut Renderer,
        theme: &Theme,
        s: &renderer::Style,
        l: Layout<'_>,
        c: mouse::Cursor,
        v: &Rectangle,
    ) {
        self.body
            .as_widget()
            .draw(&t.children[0], r, theme, s, l, c, v);
    }
    fn mouse_interaction(
        &self,
        t: &Tree,
        l: Layout<'_>,
        c: mouse::Cursor,
        v: &Rectangle,
        r: &Renderer,
    ) -> mouse::Interaction {
        self.body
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
    ) -> Option<overlay::Element<'a, M, Theme, Renderer>> {
        if self.menu || self.v.blocked {
            return None;
        }
        self.body
            .as_widget_mut()
            .overlay(&mut t.children[0], l, r, v, tr)
    }
}
