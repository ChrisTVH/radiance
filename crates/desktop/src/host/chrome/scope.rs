//! Route configurable accelerators only while the Iced browser chrome owns input.
use super::*;
use iced::{
    Event as IcedEvent, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
        widget::{
            Id, Operation, Tree,
            operation::{Focusable, Scrollable},
            tree,
        },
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
#[derive(Default)]
struct Focused {
    target: Option<(Id, Rectangle)>,
    translation: Vector,
    pending_scroll: Option<Vector>,
}
impl Operation for Focused {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        let previous = self.translation;
        if let Some(translation) = self.pending_scroll.take() {
            self.translation += translation;
        }
        visit(self);
        self.translation = previous;
    }
    fn scrollable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.pending_scroll = Some(translation);
    }
    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, focus: &mut dyn Focusable) {
        if self.target.is_none()
            && focus.is_focused()
            && let Some(id) = id
        {
            let mut bounds = bounds;
            bounds.x -= self.translation.x;
            bounds.y -= self.translation.y;
            self.target = Some((id.clone(), bounds));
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
        if self.v.blocked || self.menu {
            self.body.as_widget_mut().operate(
                &mut t.children[0],
                l,
                r,
                &mut crate::host::surface::MeasureOnly(op),
            );
            return;
        }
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
            if let IcedEvent::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                repeat,
                ..
            }) = event
            {
                use keyboard::key::Named;
                let message = match key {
                    keyboard::Key::Named(Named::Escape) if !repeat => Some(Event::Dismiss),
                    keyboard::Key::Named(Named::ArrowDown) => {
                        Some(Event::MenuStep(1, self.v.catalog_available))
                    }
                    keyboard::Key::Named(Named::ArrowUp) => {
                        Some(Event::MenuStep(-1, self.v.catalog_available))
                    }
                    keyboard::Key::Named(Named::Enter | Named::Space) if !repeat => {
                        Some(Event::MenuChoose(self.v.catalog_available))
                    }
                    _ => None,
                };
                if modifiers.is_empty()
                    && let Some(message) = message
                {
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
            modified_key,
            modifiers,
            repeat,
            ..
        }) = event
        {
            if matches!(key, keyboard::Key::Named(keyboard::key::Named::AltGraph)) {
                focus.alt_graph = true;
            }
            if !focus.alt_graph && !shell.is_event_captured() {
                use keyboard::{Modifiers, key::Named};
                let context = (matches!(key, keyboard::Key::Named(Named::ContextMenu))
                    && modifiers.is_empty())
                    || (matches!(key, keyboard::Key::Named(Named::F10))
                        && *modifiers == Modifiers::SHIFT);
                if matches!(key, keyboard::Key::Named(Named::Tab))
                    && (modifiers.is_empty() || *modifiers == Modifiers::SHIFT)
                {
                    // Tab can place focus in the opposite Iced pane. A past click
                    // in this pane must not keep its accelerators authoritative.
                    focus.inside = false;
                }
                let move_tab = if modifiers.is_empty() {
                    TabFocus::from_key(key)
                } else {
                    None
                };
                let accelerator = crate::host::surface::resolve_shortcut(
                    self.v.shortcuts,
                    key,
                    modified_key,
                    *modifiers,
                );
                if context || move_tab.is_some() || accelerator.is_some() {
                    let mut focused = Focused::default();
                    self.body
                        .as_widget_mut()
                        .operate(&mut t.children[0], l, r, &mut focused);
                    let page = focused
                        .target
                        .as_ref()
                        .is_some_and(|(id, _)| *id == Id::new(crate::host::surface::PAGE_FOCUS));
                    // The real native surface handles its own shortcuts, text
                    // composition and Tab order. Do not steal printable keys or
                    // browser accelerators after keyboard focus enters it.
                    if !page {
                        let tabs = &self.v.snapshot.tabs;
                        let focused_tab = if context || move_tab.is_some() {
                            focused.target.as_ref().and_then(|(target, _)| {
                                tabs.iter()
                                    .position(|tab| *target == Id::from(strip::tab_id(tab.id)))
                            })
                        } else {
                            None
                        };
                        let message = if context {
                            focused.target.as_ref().and_then(|(target, bounds)| {
                                let menu = if *target == Id::new(strip::ADD_TAB) {
                                    state::Menu::Profiles
                                } else {
                                    state::Menu::Tab(tabs[focused_tab?].id)
                                };
                                Some(Event::KeyboardMenu(
                                    menu,
                                    bounds.x - l.bounds().x,
                                    self.v.catalog_available,
                                ))
                            })
                        } else if let (Some(direction), Some(index)) = (move_tab, focused_tab) {
                            Some(Event::FocusTab(
                                tabs[direction.target(index, tabs.len())].id,
                            ))
                        } else if focused.target.is_some() || focus.inside {
                            accelerator.map(Event::Shortcut)
                        } else {
                            None
                        };
                        if let Some(message) = message {
                            if !repeat || move_tab.is_some() {
                                shell.publish((self.emit)(message));
                            }
                            shell.capture_event();
                            return;
                        }
                    }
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

#[derive(Clone, Copy)]
enum TabFocus {
    Previous,
    Next,
    First,
    Last,
}

impl TabFocus {
    fn from_key(key: &keyboard::Key) -> Option<Self> {
        use keyboard::key::Named;
        Some(match key {
            keyboard::Key::Named(Named::ArrowLeft) => Self::Previous,
            keyboard::Key::Named(Named::ArrowRight) => Self::Next,
            keyboard::Key::Named(Named::Home) => Self::First,
            keyboard::Key::Named(Named::End) => Self::Last,
            _ => return None,
        })
    }

    fn target(self, index: usize, count: usize) -> usize {
        match self {
            Self::Previous => (index + count - 1) % count,
            Self::Next => (index + 1) % count,
            Self::First => 0,
            Self::Last => count - 1,
        }
    }
}
