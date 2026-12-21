//! Context actions for text inputs, using Iced's existing editor and clipboard.

use crate::{app::Message, color};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, clipboard, layout, mouse, overlay,
        renderer,
        text::{self, Renderer as _},
        widget::{Operation, Tree, operation::TextInput as _, tree},
    },
    alignment, keyboard,
    widget::text_input::{self, Value, cursor},
};
use radiance_desktop::{i18n::Language, theme::Colors};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Editable,
    Private,
    ReadOnly,
    PrivateReadOnly,
}

impl Access {
    fn can_edit(self) -> bool {
        matches!(self, Self::Editable | Self::Private)
    }

    fn can_export(self) -> bool {
        matches!(self, Self::Editable | Self::ReadOnly)
    }
}

#[derive(Clone, Copy, Default)]
enum PasteMode {
    #[default]
    SingleLine,
    BatchLinks,
}

impl PasteMode {
    fn accepts(self, text: &str) -> bool {
        match self {
            Self::SingleLine => text.chars().any(|c| !c.is_control()),
            Self::BatchLinks => text.chars().any(|c| !c.is_control() && !c.is_whitespace()),
        }
    }

    fn read(self, clipboard: &dyn Clipboard) -> Option<String> {
        clipboard
            .read(clipboard::Kind::Standard)
            .filter(|text| self.accepts(text))
    }
}

pub(crate) fn text_context<'a>(
    input: impl Into<Element<'a, Message>>,
    value: &str,
    language: Language,
    colors: Colors,
    access: Access,
) -> Element<'a, Message> {
    context(
        input,
        value,
        language,
        colors,
        access,
        PasteMode::SingleLine,
    )
}

pub(super) fn batch_link_context<'a>(
    input: text_input::TextInput<'a, Message>,
    value: &str,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    context(
        input,
        value,
        language,
        colors,
        Access::Editable,
        PasteMode::BatchLinks,
    )
}

fn context<'a>(
    input: impl Into<Element<'a, Message>>,
    value: &str,
    language: Language,
    colors: Colors,
    access: Access,
    paste: PasteMode,
) -> Element<'a, Message> {
    Element::new(TextContext {
        input: input.into(),
        language,
        colors,
        access,
        paste,
        has_text: !value.is_empty(),
    })
}

struct TextContext<'a> {
    input: Element<'a, Message>,
    language: Language,
    colors: Colors,
    access: Access,
    paste: PasteMode,
    has_text: bool,
}

type EditorState = text_input::State<<Renderer as text::Renderer>::Paragraph>;

fn editor_tree(tree: &Tree) -> Option<&Tree> {
    if tree.tag == tree::Tag::of::<EditorState>() {
        Some(tree)
    } else if let [child] = tree.children.as_slice() {
        editor_tree(child)
    } else {
        None
    }
}

fn editor_state_mut(tree: &mut Tree) -> Option<&mut EditorState> {
    if tree.tag == tree::Tag::of::<EditorState>() {
        Some(tree.state.downcast_mut())
    } else if let [child] = tree.children.as_mut_slice() {
        editor_state_mut(child)
    } else {
        None
    }
}

fn editor_cursor(state: &EditorState, has_text: bool) -> cursor::State {
    // Iced's operation returns the placeholder when the value is empty.
    state
        .cursor()
        .state(&Value::new(if has_text { state.text() } else { "" }))
}

#[derive(Default)]
struct State {
    anchor: Option<Point>,
    hovered: Option<Action>,
    actions: Actions,
    modifiers: keyboard::Modifiers,
}

#[derive(Default)]
struct Actions {
    copy: bool,
    cut: bool,
    paste: bool,
    select_all: bool,
}

impl Actions {
    fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Copy => self.copy,
            Action::Cut => self.cut,
            Action::Paste => self.paste,
            Action::SelectAll => self.select_all,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Action {
    const ALL: [Self; 4] = [Self::Cut, Self::Copy, Self::Paste, Self::SelectAll];

    fn labels(self, language: Language) -> (&'static str, &'static str, &'static str) {
        let (english, spanish, key) = match self {
            Self::Cut => ("Cut", "Cortar", "X"),
            Self::Copy => ("Copy", "Copiar", "C"),
            Self::Paste => ("Paste", "Pegar", "V"),
            Self::SelectAll => ("Select all", "Seleccionar todo", "A"),
        };
        (
            if language == Language::Spanish {
                spanish
            } else {
                english
            },
            key,
            if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl+"
            },
        )
    }

    fn key(self) -> &'static str {
        match self {
            Self::Cut => "x",
            Self::Copy => "c",
            Self::Paste => "v",
            Self::SelectAll => "a",
        }
    }
}

impl Widget<Message, Theme, Renderer> for TextContext<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }
    fn size(&self) -> Size<Length> {
        self.input.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.input.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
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
        shell: &mut Shell<'_, Message>,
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
                    && matches!(self.paste, PasteMode::SingleLine) =>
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
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
        ) && let Some(position) = cursor.position_over(layout.bounds())
            && viewport.contains(position)
        {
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
                    && self.paste.read(input_clipboard).is_some(),
                select_all: self.has_text && editor.is_some(),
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
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        if let Some(anchor) = state.anchor {
            return Some(overlay::Element::new(Box::new(Menu {
                anchor: anchor + translation,
                state,
                input: self.input.as_widget_mut(),
                tree: &mut tree.children[0],
                input_layout: layout,
                input_viewport: *viewport,
                paste: self.paste,
                has_text: self.has_text,
                language: self.language,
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

const MENU_WIDTH: f32 = 213.0;
const ROW_HEIGHT: f32 = 30.0;
const PAD: f32 = 4.0;

struct Menu<'a, 'widget> {
    anchor: Point,
    state: &'a mut State,
    input: &'a mut dyn Widget<Message, Theme, Renderer>,
    tree: &'a mut Tree,
    input_layout: Layout<'widget>,
    input_viewport: Rectangle,
    paste: PasteMode,
    has_text: bool,
    language: Language,
    colors: Colors,
}

impl Menu<'_, '_> {
    fn row_height(bounds: Rectangle) -> f32 {
        ((bounds.height - 2.0 * PAD).max(0.0) / Action::ALL.len() as f32).min(ROW_HEIGHT)
    }

    fn rows(bounds: Rectangle) -> impl Iterator<Item = (Action, Rectangle)> {
        let height = Self::row_height(bounds);
        Action::ALL
            .into_iter()
            .enumerate()
            .map(move |(index, action)| {
                (
                    action,
                    Rectangle {
                        x: bounds.x + PAD,
                        y: bounds.y + PAD + index as f32 * height,
                        width: (bounds.width - 2.0 * PAD).max(0.0),
                        height,
                    },
                )
            })
    }

    fn active_row(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Action> {
        let position = cursor.position()?;
        Self::rows(bounds).find_map(|(action, row)| {
            (self.state.actions.enabled(action) && row.contains(position)).then_some(action)
        })
    }

    fn dispatch(
        &mut self,
        action: Action,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        if matches!(action, Action::Paste) {
            // The system clipboard may have changed since the menu opened.
            // Pass the exact value just validated to the editor; a second OS
            // read could be empty and Iced would delete the current selection.
            let Some(content) = self.paste.read(clipboard) else {
                return;
            };
            if matches!(self.paste, PasteMode::BatchLinks) {
                shell.publish(Message::BatchPasteFromMenu(content));
            } else {
                self.edit(action, renderer, &mut PasteClipboard(content), shell);
            }
        } else {
            self.edit(action, renderer, clipboard, shell);
        }
    }

    fn edit(
        &mut self,
        action: Action,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(editor) = editor_state_mut(self.tree) else {
            return;
        };
        let selection = editor_cursor(editor, self.has_text);
        // Iced deletes a grapheme on Cut without a selection. Check again
        // here instead of assuming the state still matches the open menu.
        if matches!(action, Action::Cut | Action::Copy)
            && !matches!(selection, cursor::State::Selection { .. })
        {
            return;
        }
        let temporary_focus = !editor.is_focused();
        if temporary_focus {
            // Iced's focus() moves the caret to the end. Restore the native
            // position and selection (including its direction) before editing.
            editor.focus();
            match selection {
                cursor::State::Index(index) => editor.move_cursor_to(index),
                cursor::State::Selection { start, end } => editor.select_range(start, end),
            }
        }
        shortcut(self, action, renderer, clipboard, shell);
        if temporary_focus && let Some(editor) = editor_state_mut(self.tree) {
            editor.unfocus();
        }
    }
}

struct PasteClipboard(String);

impl Clipboard for PasteClipboard {
    fn read(&self, kind: clipboard::Kind) -> Option<String> {
        matches!(kind, clipboard::Kind::Standard).then(|| self.0.clone())
    }
    fn write(&mut self, _: clipboard::Kind, _: String) {}
}

fn shortcut(
    menu: &mut Menu<'_, '_>,
    action: Action,
    renderer: &Renderer,
    clipboard: &mut dyn Clipboard,
    shell: &mut Shell<'_, Message>,
) {
    let modifiers = keyboard::Modifiers::COMMAND;
    let key = keyboard::Key::Character(action.key().into());
    let physical_key =
        keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
    let release = keyboard::Event::KeyReleased {
        key: key.clone(),
        modified_key: key.clone(),
        physical_key,
        location: keyboard::Location::Standard,
        modifiers,
    };
    // A held Ctrl+V can leave a repeated-paste buffer in the editor.
    // A separate menu action must use this click's clipboard snapshot.
    let clear_paste = matches!(action, Action::Paste).then(|| release.clone());
    for event in clear_paste.into_iter().chain([
        keyboard::Event::ModifiersChanged(modifiers),
        keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key.clone(),
            physical_key,
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        },
        release,
        keyboard::Event::ModifiersChanged(menu.state.modifiers),
    ]) {
        menu.input.update(
            menu.tree,
            &Event::Keyboard(event),
            menu.input_layout,
            mouse::Cursor::Unavailable,
            renderer,
            clipboard,
            shell,
            &menu.input_viewport,
        );
    }
}

impl overlay::Overlay<Message, Theme, Renderer> for Menu<'_, '_> {
    fn layout(&mut self, _: &Renderer, available: Size) -> layout::Node {
        let size = Size::new(
            MENU_WIDTH.min(available.width),
            (2.0 * PAD + ROW_HEIGHT * Action::ALL.len() as f32).min(available.height),
        );
        let x = self
            .anchor
            .x
            .clamp(0.0, (available.width - size.width).max(0.0));
        let y = if self.anchor.y + size.height > available.height {
            (self.anchor.y - size.height).max(0.0)
        } else {
            self.anchor.y.max(0.0)
        };
        layout::Node::new(size).move_to(Point::new(x, y))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        // Fill two rectangles so the software renderer does not soften
        // the corners when stroking a one-pixel border.
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                snap: true,
                ..renderer::Quad::default()
            },
            color(self.colors.rule),
        );
        let panel = bounds.shrink(1.0);
        if panel.width > 0.0 && panel.height > 0.0 {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: panel,
                    snap: true,
                    ..renderer::Quad::default()
                },
                color(self.colors.panel),
            );
        }
        let active = self.active_row(bounds, cursor);
        for (action, row) in Self::rows(bounds) {
            let height = row.height;
            let enabled = self.state.actions.enabled(action);
            let hovered = Some(action) == active;
            if hovered {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: row,
                        ..renderer::Quad::default()
                    },
                    color(self.colors.selected),
                );
            }
            let ink = color(if hovered {
                self.colors.on_selected
            } else if enabled {
                self.colors.text
            } else {
                self.colors.muted
            });
            let (label, key, modifier) = action.labels(self.language);
            draw_text(
                renderer,
                label.into(),
                Point::new(row.x + 8.0, row.y + height / 2.0),
                row,
                ink,
                alignment::Horizontal::Left,
            );
            draw_text(
                renderer,
                format!("{modifier}{key}"),
                Point::new(row.x + (row.width - 8.0).max(0.0), row.y + height / 2.0),
                row,
                ink,
                alignment::Horizontal::Right,
            );
        }
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        // An event batch can retain this overlay briefly after it closes.
        if self.state.anchor.is_none() {
            return;
        }
        match event {
            Event::Mouse(
                mouse::Event::CursorMoved { .. }
                | mouse::Event::CursorEntered
                | mouse::Event::CursorLeft,
            ) => {
                let row = if matches!(event, Event::Mouse(mouse::Event::CursorLeft)) {
                    None
                } else {
                    self.active_row(layout.bounds(), cursor)
                };
                if self.state.hovered != row {
                    self.state.hovered = row;
                    shell.request_redraw();
                }
                return;
            }
            Event::Window(iced::window::Event::RedrawRequested(_)) => {
                self.state.hovered = self.active_row(layout.bounds(), cursor);
                return;
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(action) = self.active_row(layout.bounds(), cursor) {
                    self.dispatch(action, renderer, clipboard, shell);
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Mouse(mouse::Event::WheelScrolled { .. })
            | Event::Window(iced::window::Event::Unfocused) => {}
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => shell.capture_event(),
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.state.modifiers = *modifiers;
                return;
            }
            _ => return,
        }
        self.state.anchor = None;
        self.state.hovered = None;
        shell.request_redraw();
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
    ) -> mouse::Interaction {
        if self.state.anchor.is_none() || !cursor.is_over(layout.bounds()) {
            mouse::Interaction::None
        } else if self.active_row(layout.bounds(), cursor).is_some() {
            mouse::Interaction::Pointer
        } else {
            // A disabled row or padding still belongs to the opaque menu.
            mouse::Interaction::Idle
        }
    }
}

fn draw_text(
    renderer: &mut Renderer,
    content: String,
    position: Point,
    bounds: Rectangle,
    ink: Color,
    align_x: alignment::Horizontal,
) {
    renderer.fill_text(
        text::Text {
            content,
            bounds: bounds.size(),
            size: Pixels(13.0),
            line_height: text::LineHeight::default(),
            font: Font::DEFAULT,
            align_x: align_x.into(),
            align_y: alignment::Vertical::Center,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        },
        position,
        ink,
        bounds,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{advanced::renderer::Headless, futures::FutureExt, widget::text_input};
    use radiance_desktop::theme::Appearance;
    use std::cell::Cell;

    #[derive(Default)]
    struct MemoryClipboard {
        value: String,
        writes: usize,
        reads: Cell<usize>,
    }

    impl Clipboard for MemoryClipboard {
        fn read(&self, kind: clipboard::Kind) -> Option<String> {
            assert!(matches!(kind, clipboard::Kind::Standard));
            self.reads.set(self.reads.get() + 1);
            Some(self.value.clone())
        }

        fn write(&mut self, _: clipboard::Kind, value: String) {
            self.value = value;
            self.writes += 1;
        }
    }

    struct Fixture {
        input: Element<'static, Message>,
        tree: Tree,
        renderer: Renderer,
        node: layout::Node,
        viewport: Rectangle,
        clipboard: MemoryClipboard,
    }

    impl Fixture {
        fn new(access: Access) -> Self {
            Self::with_value("árbol", access, PasteMode::SingleLine)
        }

        fn with_value(value: &str, access: Access, paste: PasteMode) -> Self {
            let renderer =
                <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                    .now_or_never()
                    .flatten()
                    .expect("software renderer");
            let field = text_input("placeholder", value).on_input(Message::Search);
            let mut input = context(
                field,
                value,
                Language::Spanish,
                *Appearance::Dark.colors(),
                access,
                paste,
            );
            let mut tree = Tree::new(input.as_widget());
            let size = Size::new(200.0, 100.0);
            let node = input.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, size),
            );
            Self {
                input,
                tree,
                renderer,
                node,
                viewport: Rectangle::with_size(size),
                clipboard: MemoryClipboard::default(),
            }
        }

        fn open(&mut self, button: mouse::Button) {
            let bounds = self.node.bounds();
            self.input.as_widget_mut().update(
                &mut self.tree,
                &Event::Mouse(mouse::Event::ButtonPressed(button)),
                Layout::new(&self.node),
                mouse::Cursor::Available(Point::new(bounds.x + 25.0, bounds.y + 10.0)),
                &self.renderer,
                &mut self.clipboard,
                &mut Shell::new(&mut Vec::new()),
                &self.viewport,
            );
        }

        fn click(&mut self, row: usize) -> Vec<Message> {
            self.open(mouse::Button::Right);
            self.click_open(row)
        }

        fn actions(&self) -> [bool; 4] {
            let state = self.tree.state.downcast_ref::<State>();
            Action::ALL.map(|action| state.actions.enabled(action))
        }

        fn select(&mut self, start: usize, end: usize) {
            editor_state_mut(&mut self.tree.children[0])
                .unwrap()
                .select_range(start, end);
        }

        fn click_open(&mut self, row: usize) -> Vec<Message> {
            let mut overlay = self
                .input
                .as_widget_mut()
                .overlay(
                    &mut self.tree,
                    Layout::new(&self.node),
                    &self.renderer,
                    &self.viewport,
                    Vector::ZERO,
                )
                .expect("right click opens the menu");
            let node = overlay
                .as_overlay_mut()
                .layout(&self.renderer, self.viewport.size());
            let bounds = node.bounds();
            assert_eq!(bounds.intersection(&self.viewport), Some(bounds));
            let y = bounds.y + PAD + Menu::row_height(bounds) * (row as f32 + 0.5);
            let mut messages = Vec::new();
            overlay.as_overlay_mut().update(
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Layout::new(&node),
                mouse::Cursor::Available(Point::new(bounds.x + 8.0, y)),
                &self.renderer,
                &mut self.clipboard,
                &mut Shell::new(&mut messages),
            );
            drop(overlay);
            assert!(self.tree.state.downcast_ref::<State>().anchor.is_none());
            messages
        }

        fn focused(&self) -> bool {
            editor_tree(&self.tree.children[0])
                .unwrap()
                .state
                .downcast_ref::<EditorState>()
                .is_focused()
        }
    }

    #[test]
    fn keyboard_shortcuts_respect_privacy_selection_and_usable_clipboard_text() {
        for (access, command, selection, accepted) in [
            (Access::Private, "x", true, false),
            (Access::Private, "c", true, false),
            (Access::Editable, "v", true, false),
            (Access::Editable, "x", false, false),
            (Access::Editable, "x", true, true),
        ] {
            let mut fixture = Fixture::new(access);
            fixture.open(mouse::Button::Left);
            fixture.select(0, if selection { 1 } else { 0 });
            let key = keyboard::Key::Character(command.into());
            let modifiers = keyboard::Modifiers::COMMAND;
            let mut messages = vec![];
            for event in [
                keyboard::Event::ModifiersChanged(modifiers),
                keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Standard,
                    modifiers,
                    text: None,
                    repeat: false,
                },
            ] {
                fixture.input.as_widget_mut().update(
                    &mut fixture.tree,
                    &Event::Keyboard(event),
                    Layout::new(&fixture.node),
                    mouse::Cursor::Unavailable,
                    &fixture.renderer,
                    &mut fixture.clipboard,
                    &mut Shell::new(&mut messages),
                    &fixture.viewport,
                );
            }
            assert_eq!(fixture.clipboard.writes, usize::from(accepted));
            if accepted {
                assert!(matches!(messages.as_slice(), [Message::Search(text)] if text == "rbol"));
                assert_eq!(fixture.clipboard.value, "á");
            } else {
                assert!(messages.is_empty());
            }
        }
    }

    #[test]
    fn editing_actions_use_native_selection_and_clipboard() {
        let mut fixture = Fixture::new(Access::Editable);
        fixture.open(mouse::Button::Left);
        assert!(fixture.tree.state.downcast_ref::<State>().anchor.is_none());
        assert!(fixture.focused());
        assert!(
            fixture.click(0).is_empty(),
            "Cut must not delete without a selection"
        );
        assert!(fixture.click(3).is_empty());
        assert!(fixture.click(1).is_empty());
        assert_eq!(fixture.clipboard.value, "árbol");
        assert!(
            matches!(fixture.click(0).as_slice(), [Message::Search(value)] if value.is_empty())
        );
        fixture.clipboard.value = "nueva línea\n".into();
        assert!(
            matches!(fixture.click(2).as_slice(), [Message::Search(value)] if value == "nueva línea")
        );
    }

    #[test]
    fn selecting_all_on_an_unfocused_field_can_be_followed_by_copy() {
        let mut fixture = Fixture::new(Access::Editable);
        assert!(!fixture.focused());
        fixture.click(3);
        assert!(!fixture.focused());
        fixture.click(1);
        assert_eq!(fixture.clipboard.value, "árbol");
        assert!(!fixture.focused());
    }

    #[test]
    fn private_fields_never_export_and_temporary_focus_is_restored() {
        let mut fixture = Fixture::new(Access::Private);
        assert!(!fixture.focused());
        fixture.clipboard.value = "incoming".into();
        assert!(
            matches!(fixture.click(2).as_slice(), [Message::Search(value)] if value.contains("incoming"))
        );
        assert!(!fixture.focused());
        fixture.open(mouse::Button::Left);
        fixture.click(3);
        assert!(fixture.click(0).is_empty());
        assert!(fixture.click(1).is_empty());
        assert_eq!(fixture.clipboard.writes, 0);
    }

    #[test]
    fn availability_tracks_actual_text_selection_and_standard_clipboard() {
        for (text, selection, clip, access, expected) in [
            (
                "",
                (0, 22),
                "",
                Access::Editable,
                [false, false, false, false],
            ),
            (
                "",
                (0, 0),
                " ",
                Access::Editable,
                [false, false, true, false],
            ),
            (
                "abc",
                (0, 0),
                "ink",
                Access::Editable,
                [false, false, true, true],
            ),
            (
                "abc",
                (2, 1),
                "\r\n",
                Access::Editable,
                [true, true, false, true],
            ),
            (
                "abc",
                (4, 23),
                "ink",
                Access::Editable,
                [false, false, true, true],
            ),
            (
                "abc",
                (0, 2),
                "ink",
                Access::ReadOnly,
                [false, true, false, true],
            ),
            (
                "abc",
                (0, 2),
                "ink",
                Access::Private,
                [false, false, true, true],
            ),
            (
                "abc",
                (0, 2),
                "ink",
                Access::PrivateReadOnly,
                [false, false, false, true],
            ),
        ] {
            let mut fixture = Fixture::with_value(text, access, PasteMode::SingleLine);
            fixture.select(selection.0, selection.1);
            fixture.clipboard.value = clip.into();
            fixture.open(mouse::Button::Right);
            assert_eq!(fixture.actions(), expected);
            assert_eq!(
                fixture.clipboard.reads.get(),
                usize::from(access.can_edit())
            );
            assert_eq!(fixture.clipboard.writes, 0);
            assert!(!fixture.focused());
        }
    }

    #[test]
    fn action_preserves_unfocused_native_partial_selection() {
        let mut fixture = Fixture::new(Access::Editable);
        fixture.select(3, 1);
        assert!(!fixture.focused());
        assert!(fixture.click(1).is_empty());
        assert_eq!(fixture.clipboard.value, "rb");
        assert!(!fixture.focused());
        assert!(matches!(fixture.click(0).as_slice(), [Message::Search(value)] if value == "áol"));
        assert!(!fixture.focused());
    }

    #[test]
    fn paste_revalidates_without_deleting_selection_or_reading_twice_on_click() {
        let mut fixture = Fixture::new(Access::Editable);
        fixture.select(0, usize::MAX);
        fixture.clipboard.value = "old".into();
        fixture.open(mouse::Button::Right);
        assert_eq!(fixture.clipboard.reads.get(), 1);
        assert!(fixture.actions()[2]);
        fixture.clipboard.value = "\r\n".into();
        assert!(
            fixture.click_open(2).is_empty(),
            "stale Paste should not clear selection"
        );
        assert_eq!(fixture.clipboard.reads.get(), 2);

        fixture.clipboard.value = "first".into();
        fixture.open(mouse::Button::Right);
        fixture.clipboard.value = " new\t\n".into();
        assert!(
            matches!(fixture.click_open(2).as_slice(), [Message::Search(value)] if value == " new")
        );
        assert_eq!(fixture.clipboard.reads.get(), 4);
    }

    #[test]
    fn batch_paste_checks_for_content_and_keeps_every_line() {
        let mut fixture = Fixture::with_value("", Access::Editable, PasteMode::BatchLinks);
        fixture.clipboard.value = " \n\t ".into();
        assert!(fixture.click(2).is_empty());
        assert_eq!(
            fixture.clipboard.reads.get(),
            1,
            "disabled Paste never reads on click"
        );
        let lines = "https://example.test/uno\nhttps://example.test/dos";
        fixture.clipboard.value = lines.into();
        assert!(
            matches!(fixture.click(2).as_slice(), [Message::BatchPasteFromMenu(text)] if text == lines)
        );
        assert_eq!(fixture.clipboard.reads.get(), 3);
    }

    #[test]
    fn scrolled_field_near_window_corner_hits_only_painted_enabled_rows() {
        use iced::advanced::widget::{
            Id,
            operation::scrollable::{RelativeOffset, snap_to},
        };
        use iced::widget::{Space, column, scrollable};

        let fixture = Fixture::new(Access::Private);
        let mut form = Element::new(
            scrollable(column![Space::new().height(430), fixture.input,])
                .id("form")
                .height(Length::Fill),
        );
        let mut tree = Tree::new(form.as_widget());
        let viewport = Rectangle::with_size(Size::new(260.0, 160.0));
        let node = form.as_widget_mut().layout(
            &mut tree,
            &fixture.renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        form.as_widget_mut().operate(
            &mut tree,
            Layout::new(&node),
            &fixture.renderer,
            &mut snap_to::<()>(
                Id::new("form"),
                RelativeOffset {
                    x: None,
                    y: Some(1.0),
                },
            ),
        );
        let anchor = Point::new(230.0, 150.0);
        let x = viewport.width - MENU_WIDTH;
        let y = anchor.y - (PAD * 2.0 + 4.0 * ROW_HEIGHT);
        let paste_y = y + PAD + 2.5 * ROW_HEIGHT;
        let mut clipboard = MemoryClipboard {
            value: "fixture".into(),
            writes: 0,
            reads: Cell::new(0),
        };
        for (position, interaction, paste) in [
            (
                Point::new(x + 1.0, paste_y),
                mouse::Interaction::Idle,
                false,
            ),
            (
                Point::new(x + 25.0, y + PAD + ROW_HEIGHT * 1.5),
                mouse::Interaction::Idle,
                false,
            ),
            (
                Point::new(x - 1.0, paste_y),
                mouse::Interaction::None,
                false,
            ),
            (
                Point::new(x + 25.0, paste_y),
                mouse::Interaction::Pointer,
                true,
            ),
        ] {
            let mut messages = vec![];
            form.as_widget_mut().update(
                &mut tree,
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                Layout::new(&node),
                mouse::Cursor::Available(anchor),
                &fixture.renderer,
                &mut clipboard,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            let mut menu = overlay::Nested::new(
                form.as_widget_mut()
                    .overlay(
                        &mut tree,
                        Layout::new(&node),
                        &fixture.renderer,
                        &viewport,
                        Vector::ZERO,
                    )
                    .expect("field visible after scrolling"),
            );
            let popup = menu.layout(&fixture.renderer, viewport.size());
            let cursor = mouse::Cursor::Available(position);
            assert_eq!(
                menu.mouse_interaction(Layout::new(&popup), cursor, &fixture.renderer),
                interaction
            );
            let mut shell = Shell::new(&mut messages);
            menu.update(
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Layout::new(&popup),
                cursor,
                &fixture.renderer,
                &mut clipboard,
                &mut shell,
            );
            assert!(shell.is_event_captured());
            assert_eq!(
                messages
                    .iter()
                    .any(|m| matches!(m, Message::Search(value) if value.contains("fixture"))),
                paste
            );
            assert_eq!(clipboard.writes, 0);
        }
    }

    #[test]
    fn escape_and_outside_click_close_without_editing() {
        let mut fixture = Fixture::new(Access::Editable);
        let escape = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Escape),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        for event in [
            escape,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        ] {
            fixture.open(mouse::Button::Right);
            let mut overlay = fixture
                .input
                .as_widget_mut()
                .overlay(
                    &mut fixture.tree,
                    Layout::new(&fixture.node),
                    &fixture.renderer,
                    &fixture.viewport,
                    Vector::ZERO,
                )
                .unwrap();
            let node = overlay
                .as_overlay_mut()
                .layout(&fixture.renderer, fixture.viewport.size());
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            overlay.as_overlay_mut().update(
                &event,
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &fixture.renderer,
                &mut fixture.clipboard,
                &mut shell,
            );
            assert!(shell.is_event_captured());
            assert!(messages.is_empty());
            drop(overlay);
            assert!(fixture.tree.state.downcast_ref::<State>().anchor.is_none());
        }
    }
}
