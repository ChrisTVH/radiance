//! Shared focusable controls and typed metadata from the live widget tree.
use crate::{
    color,
    ui::{focus::ControlFocus, style::control_border},
};
use iced::{
    Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Id, Operation, Tree, operation::Focusable, tree},
    },
    keyboard,
    widget::Button,
};
use radiance_desktop::theme::Colors;

/// Toolkit-neutral roles. Only explicit, deliberately public metadata is exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Button,
    CheckBox,
    RadioButton,
    Tab,
    TabList,
    Region,
    Menu,
    MenuItem,
    StaticText,
    TextInput,
    PasswordInput,
    SearchInput,
    ComboBox,
    Row,
    Table,
    ColumnHeader,
    ListBox,
    ListBoxOption,
    Dialog,
    ProgressBar,
    Splitter,
}

#[derive(Clone, Debug)]
pub(crate) struct Semantic {
    pub id: Id,
    pub role: Role,
    pub name: String,
    pub disabled: bool,
    pub focused: bool,
    pub selected: Option<bool>,
    pub checked: Option<bool>,
    pub expanded: Option<bool>,
    pub parent: Option<Id>,
    pub active_descendant: Option<Id>,
    pub numeric_percent: Option<f64>,
    pub public_value: Option<String>,
}

impl Semantic {
    pub(crate) fn new(id: impl Into<Id>, role: Role, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role,
            name: name.into(),
            disabled: false,
            focused: false,
            selected: None,
            checked: None,
            expanded: None,
            parent: None,
            active_descendant: None,
            numeric_percent: None,
            public_value: None,
        }
    }
    /// Only an explicitly public, application-owned choice label. Never use
    /// this for user input, URLs, filenames, paths or private profile names.
    pub(crate) fn public_value(mut self, value: Option<String>) -> Self {
        self.public_value = value;
        self
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub(crate) fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }
    pub(crate) fn parent(mut self, id: impl Into<Id>) -> Self {
        self.parent = Some(id.into());
        self
    }
    pub(crate) fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }
}

/// Collect only for the current tree publication. The action is identical to
/// the button's pointer action. Never log or serialize application messages.
pub(crate) struct Activation<M>(pub M);

/// A private widget overlay whose actions are not yet exported. A semantic
/// operation must retire the underlying public routes while it owns input.
pub(crate) struct SemanticCover;

/// A button with a single action and explicit semantic identity. The wrapper
/// supplies the same action to Iced for pointer activation and to the keyboard.
pub(crate) fn control<'a, M: Clone + 'static>(
    child: Button<'a, M>,
    action: Option<M>,
    semantic: Semantic,
    colors: Colors,
) -> Element<'a, M> {
    make_control(child, action, Some(semantic), colors)
}

fn make_control<'a, M: Clone + 'static>(
    child: Button<'a, M>,
    action: Option<M>,
    semantic: Option<Semantic>,
    colors: Colors,
) -> Element<'a, M> {
    let id = semantic.as_ref().map(|s| s.id.clone());
    Element::new(FocusControl {
        child: child.on_press_maybe(action.clone()).into(),
        action,
        semantic,
        id,
        outline: color(colors.bar),
    })
}

struct FocusControl<'a, M> {
    child: Element<'a, M>,
    action: Option<M>,
    semantic: Option<Semantic>,
    id: Option<Id>,
    outline: Color,
}

struct FocusState {
    id: Option<Id>,
    focus: ControlFocus,
}

impl Focusable for FocusState {
    fn is_focused(&self) -> bool {
        self.focus.is_focused()
    }
    fn focus(&mut self) {
        self.focus.focus();
    }
    fn unfocus(&mut self) {
        self.focus.unfocus();
    }
}

impl<M: Clone + 'static> Widget<M, Theme, Renderer> for FocusControl<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<FocusState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(FocusState {
            id: self.id.clone(),
            focus: ControlFocus::default(),
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
        let state = tree.state.downcast_mut::<FocusState>();
        // Reconciled lists and responsive layouts can replace a control at the
        // same structural index. Focus never transfers to a different ID.
        if self.action.is_none() || state.id != self.id {
            state.unfocus();
        }
        state.id = self.id.clone();
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.child.as_widget().size_hint()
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
        let state = tree.state.downcast_mut::<FocusState>();
        let bounds = layout.bounds();
        if self.action.is_some() {
            operation.focusable(self.id.as_ref(), bounds, state);
        }
        if let Some(metadata) = &self.semantic {
            let mut semantic = metadata.clone();
            semantic.disabled = self.action.is_none();
            semantic.focused = self.action.is_some() && state.is_focused();
            operation.custom(self.id.as_ref(), bounds, &mut semantic);
            if let Some(action) = &self.action {
                operation.custom(self.id.as_ref(), bounds, &mut Activation(action.clone()));
            }
        }
        // A specialized collector can choose not to traverse the visual
        // content; other operations (text measurement, etc.) still see it.
        operation.traverse(&mut |operation| {
            self.child
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation);
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<FocusState>();
        let bounds = layout.bounds();
        if state.focus.hide_on_pointer(event) {
            shell.request_redraw();
        }
        let pointer = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor.position(),
            Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if let Some(position) = pointer {
            // Match TextInput's pointer-focus convention. Even when an earlier
            // widget captures the click, a previously focused button clears.
            let focused = self.action.is_some()
                && !shell.is_event_captured()
                && bounds.contains(position)
                && viewport.contains(position);
            if state.focus.pointer(focused) {
                shell.request_redraw();
            }
        }
        if !shell.is_event_captured()
            && state.is_focused()
            && viewport.intersects(&bounds)
            && let Some(action) = &self.action
            && matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
                    repeat: false, modifiers, ..
                }) if modifiers.is_empty()
            )
        {
            if state.focus.keyboard() {
                shell.request_redraw();
            }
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
        if tree.state.downcast_ref::<FocusState>().focus.visible()
            && self.action.is_some()
            && let Some(clip) = layout.bounds().intersection(viewport)
        {
            renderer.with_layer(clip, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: layout.bounds(),
                        border: control_border(self.outline, 1.0),
                        snap: true,
                        ..renderer::Quad::default()
                    },
                    Color::TRANSPARENT,
                );
            });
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
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, M, Theme, Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// Annotate a widget without changing its input, layout, or drawing. The
/// collector joins focus information from the child's actual Focusable ID.
pub(crate) fn describe<'a, M: 'a>(
    child: impl Into<Element<'a, M>>,
    semantic: Semantic,
) -> Element<'a, M> {
    Element::new(Description {
        child: child.into(),
        semantic,
        activation: None,
    })
}

/// Annotate one actionable member of a composite control (for example, a
/// virtual table row). It has an action but is not an additional Tab stop.
pub(crate) fn describe_action<'a, M: Clone + 'static>(
    child: Button<'a, M>,
    semantic: Semantic,
    action: Option<M>,
) -> Element<'a, M> {
    describe_element_action(child.on_press_maybe(action.clone()), semantic, action)
}

/// Annotate an existing composite member whose mouse handler already emits
/// the supplied action, while preserving the actual widget and its layout.
pub(crate) fn describe_element_action<'a, M: Clone + 'static>(
    child: impl Into<Element<'a, M>>,
    mut semantic: Semantic,
    action: Option<M>,
) -> Element<'a, M> {
    semantic.disabled = action.is_none();
    let activation = action.map(|action| {
        Box::new(move |id: &Id, bounds: Rectangle, op: &mut dyn Operation| {
            op.custom(Some(id), bounds, &mut Activation(action.clone()));
        }) as ExportActivation<'a>
    });
    Element::new(Description {
        child: child.into(),
        semantic,
        activation,
    })
}

type ExportActivation<'a> = Box<dyn Fn(&Id, Rectangle, &mut dyn Operation) + 'a>;

struct Description<'a, M> {
    child: Element<'a, M>,
    semantic: Semantic,
    activation: Option<ExportActivation<'a>>,
}

impl<M> Widget<M, Theme, Renderer> for Description<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.child.as_widget().size_hint()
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
        let mut semantic = self.semantic.clone();
        operation.custom(Some(&self.semantic.id), layout.bounds(), &mut semantic);
        if let Some(activation) = &self.activation {
            activation(&self.semantic.id, layout.bounds(), operation);
        }
        operation.traverse(&mut |operation| {
            self.child
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation)
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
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
        )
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
        )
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
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, M, Theme, Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Point,
        advanced::{renderer::Headless, widget::operation},
        futures::FutureExt,
        widget::button,
    };
    use radiance_desktop::theme::Appearance;

    #[derive(Default)]
    struct Inspect {
        focusable: Vec<Id>,
        metadata: Vec<Semantic>,
        actions: Vec<u8>,
    }

    impl Operation for Inspect {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }

        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, _: &mut dyn Focusable) {
            if let Some(id) = id {
                self.focusable.push(id.clone());
            }
        }

        fn custom(&mut self, id: Option<&Id>, _: Rectangle, payload: &mut dyn std::any::Any) {
            if let Some(metadata) = payload.downcast_ref::<Semantic>() {
                assert_eq!(id, Some(&metadata.id));
                self.metadata.push(metadata.clone());
            }
            if let Some(activation) = payload.downcast_ref::<Activation<u8>>() {
                self.actions.push(activation.0);
            }
        }
    }

    fn candidate(id: &'static str, action: Option<u8>) -> Element<'static, u8> {
        control(
            button("Public label"),
            action,
            Semantic::new(id, Role::Button, "Public label"),
            *Appearance::Dark.colors(),
        )
    }

    #[test]
    fn enabled_action_follows_real_focus_and_disabled_action_is_not_exported() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let limits = layout::Limits::new(Size::ZERO, Size::new(180.0, 60.0));
        let mut element = candidate("test.first", Some(42));
        let mut tree = Tree::new(element.as_widget());
        let node = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let layout = Layout::new(&node);
        let mut focus = operation::focusable::focus::<()>(Id::new("test.first"));
        element
            .as_widget_mut()
            .operate(&mut tree, layout, &renderer, &mut focus);
        let mut inspect = Inspect::default();
        element
            .as_widget_mut()
            .operate(&mut tree, layout, &renderer, &mut inspect);
        assert_eq!(inspect.focusable, vec![Id::new("test.first")]);
        assert!(inspect.metadata[0].focused);
        assert_eq!(inspect.actions, vec![42]);

        // A new widget at the same tree position cannot inherit focus from
        // the old ID, nor can a disabled control retain its old action.
        for (id, action) in [("test.second", Some(43)), ("test.second", None)] {
            element = candidate(id, action);
            tree.diff(element.as_widget());
            let node = element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &limits);
            let mut inspect = Inspect::default();
            element
                .as_widget_mut()
                .operate(&mut tree, Layout::new(&node), &renderer, &mut inspect);
            assert!(!inspect.metadata[0].focused);
            assert_eq!(inspect.metadata[0].disabled, action.is_none());
            assert_eq!(inspect.focusable.len(), usize::from(action.is_some()));
            assert_eq!(inspect.actions, action.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn pointer_focus_preserves_action_without_painting_the_keyboard_outline() {
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let id = Id::new("test.focus-indicator");
        let mut element = control(
            button("Public label"),
            Some(42_u8),
            Semantic::new(id.clone(), Role::Button, "Public label"),
            Colors {
                bar: [255, 0, 0],
                ..*Appearance::Dark.colors()
            },
        );
        let mut tree = Tree::new(element.as_widget());
        let viewport = Rectangle::with_size(Size::new(180., 60.));
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let cursor = mouse::Cursor::Available(Point::new(
            layout.bounds().center_x(),
            layout.bounds().center_y(),
        ));
        let has_outline = |element: &Element<'_, u8>, renderer: &mut Renderer, tree: &Tree| {
            renderer.reset(viewport);
            element.as_widget().draw(
                tree,
                renderer,
                &Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                layout,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            renderer
                .screenshot(Size::new(180, 60), 1., Color::TRANSPARENT)
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 220 && p[1] < 35 && p[2] < 35)
        };
        assert!(!has_outline(&element, &mut renderer, &tree));
        element.as_widget_mut().operate(
            &mut tree,
            layout,
            &renderer,
            &mut operation::focusable::focus::<()>(id),
        );
        assert!(has_outline(&element, &mut renderer, &tree));

        let mut messages = Vec::new();
        let mut clipboard = iced::advanced::clipboard::Null;
        for event in [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            element.as_widget_mut().update(
                &mut tree,
                &event,
                layout,
                cursor,
                &renderer,
                &mut clipboard,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(!has_outline(&element, &mut renderer, &tree));
            let mut inspect = Inspect::default();
            element
                .as_widget_mut()
                .operate(&mut tree, layout, &renderer, &mut inspect);
            assert!(inspect.metadata[0].focused);
        }
        assert_eq!(messages, [42]);
        let key = keyboard::Key::Named(keyboard::key::Named::Enter);
        element.as_widget_mut().update(
            &mut tree,
            &Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
            layout,
            cursor,
            &renderer,
            &mut clipboard,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(has_outline(&element, &mut renderer, &tree));
        assert_eq!(messages, [42, 42]);
    }

    #[test]
    fn pointer_and_keyboard_use_same_action_and_ignore_key_repeat() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let mut element = candidate("test.same-action", Some(42));
        let mut tree = Tree::new(element.as_widget());
        let viewport = Rectangle::with_size(Size::new(180.0, 60.0));
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let cursor = mouse::Cursor::Available(Point::new(
            layout.bounds().center_x(),
            layout.bounds().center_y(),
        ));
        let mut messages = vec![];
        let mut clipboard = iced::advanced::clipboard::Null;
        let key = keyboard::Key::Named(keyboard::key::Named::Enter);
        for event in [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                key: key.clone(),
                modified_key: key.clone(),
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
            Event::Keyboard(keyboard::Event::KeyPressed {
                wayland_keyboard: None,
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: true,
            }),
        ] {
            let mut shell = Shell::new(&mut messages);
            element.as_widget_mut().update(
                &mut tree,
                &event,
                layout,
                cursor,
                &renderer,
                &mut clipboard,
                &mut shell,
                &viewport,
            );
        }
        assert_eq!(messages, vec![42, 42]);
    }
}
