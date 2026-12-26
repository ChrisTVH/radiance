//! Overlay and hit testing on the existing Iced text input.
use super::shortcuts::PasteClipboard;
use super::*;
impl<M> Widget<M, Theme, Renderer> for TextContext<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            owner: self.paste.owner(),
            ..State::default()
        })
    }
    fn size(&self) -> Size<Length> {
        self.input.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.input.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<State>().owner != self.paste.owner() {
            // Replacing the tab owner at the same widget position must discard
            // its popup, editor preedit, pending paste, selection, and focus.
            tree.state = self.state();
            tree.children = self.children();
            return;
        }
        tree.diff_children(std::slice::from_ref(&self.input));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.input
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
        if tree.state.downcast_ref::<State>().anchor.is_some() {
            operation.custom(
                None,
                layout.bounds(),
                &mut crate::ui::interaction::SemanticCover,
            );
        }
        self.input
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
            state.modifiers = *modifiers;
        }
        let mut pasted;
        let mut input_clipboard = clipboard;
        // Native Cut deletes an unselected grapheme, and native Paste with
        // no text deletes the selection. Match the menu's command guards.
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) = event
            && (state.modifiers.command() || modifiers.command())
            && let Some(command @ ('x' | 'c' | 'v')) = key.to_latin(*physical_key)
            && let Some(editor) =
                editor_tree(&tree.children[0]).map(|tree| tree.state.downcast_ref::<EditorState>())
            && editor.is_focused()
        {
            match command {
                'c' | 'x'
                    if !self.access.can_export()
                        || (command == 'x'
                            && (!self.access.can_edit()
                                || !matches!(
                                    editor_cursor(editor, self.has_text),
                                    cursor::State::Selection { .. }
                                ))) =>
                {
                    shell.capture_event();
                    return;
                }
                'v' if !modifiers.alt()
                    && !state.modifiers.alt()
                    && !matches!(self.paste, PasteMode::BatchLinks(_)) =>
                {
                    let Some(text) = self
                        .access
                        .can_edit()
                        .then(|| self.paste.read(input_clipboard))
                        .flatten()
                    else {
                        shell.capture_event();
                        return;
                    };
                    pasted = PasteClipboard(text);
                    input_clipboard = &mut pasted;
                }
                _ => {}
            }
        }
        let mouse_anchor = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
        )
        .then(|| cursor.position_over(layout.bounds()))
        .flatten()
        .filter(|position| viewport.contains(*position));
        let keyboard_open = !shell.is_event_captured()
            && matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, repeat: false, .. })
                    if (key == &keyboard::Key::Named(keyboard::key::Named::F10)
                        && *modifiers == keyboard::Modifiers::SHIFT)
                    || (key == &keyboard::Key::Named(keyboard::key::Named::ContextMenu)
                        && modifiers.is_empty())
            )
            && editor_tree(&tree.children[0])
                .is_some_and(|tree| tree.state.downcast_ref::<EditorState>().is_focused());
        let keyboard_anchor = keyboard_open
            .then(|| layout.bounds().intersection(viewport))
            .flatten()
            .map(|bounds| Point::new(bounds.x, bounds.y + bounds.height));
        if let Some(position) = mouse_anchor.or(keyboard_anchor) {
            state.anchor = Some(position);
            state.hovered = None;
            let editor =
                editor_tree(&tree.children[0]).map(|tree| tree.state.downcast_ref::<EditorState>());
            let can_copy = self.access.can_export()
                && self.has_text
                && editor.is_some_and(|editor| {
                    matches!(editor_cursor(editor, true), cursor::State::Selection { .. })
                });
            state.actions = Actions {
                copy: can_copy,
                cut: can_copy && self.access.can_edit(),
                paste: self.access.can_edit()
                    && editor.is_some()
                    // A keyboard menu opens without reading the system
                    // clipboard. Its Paste entry validates on activation.
                    && (keyboard_open
                        || matches!(self.paste, PasteMode::ExplicitSingleLine(_))
                        || self.paste.read(input_clipboard).is_some()),
                select_all: self.has_text && editor.is_some(),
            };
            state.keyboard_choice = if keyboard_open {
                state.actions.next(None, false)
            } else {
                None
            };
            shell.invalidate_layout();
            shell.capture_event();
            shell.request_redraw();
            return;
        }
        self.input.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            input_clipboard,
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
        self.input.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.input.as_widget().mouse_interaction(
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
        let state = tree.state.downcast_mut::<State>();
        if let Some(anchor) = state.anchor {
            return Some(overlay::Element::new(Box::new(Menu {
                anchor: anchor + translation,
                state,
                input: self.input.as_widget_mut(),
                tree: &mut tree.children[0],
                input_layout: layout,
                input_viewport: *viewport,
                paste: &self.paste,
                has_text: self.has_text,
                labels: &self.labels,
                colors: self.colors,
            })));
        }
        self.input.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
