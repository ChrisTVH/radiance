use super::menu::{MENU_WIDTH, PAD, ROW_HEIGHT};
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
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let field = text_input("placeholder", value).on_input(Message::Search);
        let mut input = context(
            field,
            value,
            radiance_desktop::i18n::Language::Spanish.catalog(),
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
        let y = bounds.y + PAD + Menu::<Message>::row_height(bounds) * (row as f32 + 0.5);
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
                wayland_keyboard: None,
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
    assert!(matches!(fixture.click(0).as_slice(), [Message::Search(value)] if value.is_empty()));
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
    let mut fixture = Fixture::with_value(
        "",
        Access::Editable,
        PasteMode::BatchLinks(Message::BatchPasteFromMenu),
    );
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
        wayland_keyboard: None,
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

#[test]
fn context_actions_follow_the_passed_catalog() {
    use radiance_desktop::i18n::Language;

    for (language, expected) in [
        (Language::English, ["Cut", "Copy", "Paste", "Select all"]),
        (
            Language::Spanish,
            ["Cortar", "Copiar", "Pegar", "Seleccionar todo"],
        ),
    ] {
        let labels = Action::ALL.map(|action| action.label(language.catalog()));
        assert_eq!(labels, expected);
    }
}

#[test]
fn localized_commands_expand_the_menu_without_overlapping_shortcuts_on_small_windows() {
    let _fixture = Fixture::new(Access::Editable);
    let mut labels =
        Action::ALL.map(|action| action.label(radiance_desktop::i18n::Language::English.catalog()));
    assert_eq!(menu::menu_width(&labels, 800.0), MENU_WIDTH);
    labels[Action::SelectAll as usize] =
        "Select all of the existing text in the currently focused input field".into();
    assert!(menu::menu_width(&labels, 800.0) > MENU_WIDTH);
    for width in [3.0, 35.0, 170.0] {
        assert_eq!(menu::menu_width(&labels, width), width);
        let row = Rectangle {
            width,
            height: ROW_HEIGHT,
            ..Rectangle::default()
        };
        let (label, shortcut) = menu::text_columns(row, 42.0);
        assert!(label.x + label.width <= shortcut.x);
        assert!(shortcut.x + shortcut.width <= row.width);
    }
}

#[test]
fn browser_address_reads_only_when_paste_is_chosen() {
    let mut fixture = Fixture::with_value("", Access::Editable, PasteMode::ExplicitSingleLine(1));
    fixture.clipboard.value = "https://test.invalid/address".into();
    fixture.open(mouse::Button::Right);
    assert_eq!(
        fixture.clipboard.reads.get(),
        0,
        "opening browser chrome is not a paste gesture"
    );
    let output = fixture.click_open(2);
    assert_eq!(fixture.clipboard.reads.get(), 1);
    assert!(matches!(output.as_slice(),[Message::Search(s)] if s=="https://test.invalid/address"));
}

#[test]
fn only_replacing_a_browser_owner_resets_its_editor_and_popup() {
    fn update_owner(f: &mut Fixture, owner: u64) {
        let field = text_input("", "árbol").on_input(Message::Search);
        let next = context(
            field,
            "árbol",
            radiance_desktop::i18n::Language::Spanish.catalog(),
            *Appearance::Dark.colors(),
            Access::Editable,
            PasteMode::ExplicitSingleLine(owner),
        );
        f.tree.diff(next.as_widget());
        f.input = next;
    }
    let mut f = Fixture::with_value("árbol", Access::Editable, PasteMode::ExplicitSingleLine(1));
    editor_state_mut(&mut f.tree.children[0]).unwrap().focus();
    f.select(0, 3);
    f.open(mouse::Button::Right);
    update_owner(&mut f, 1);
    assert!(f.focused() && f.tree.state.downcast_ref::<State>().anchor.is_some());
    update_owner(&mut f, 2);
    assert!(!f.focused());
    assert!(f.tree.state.downcast_ref::<State>().anchor.is_none());
    let editor = editor_state_mut(&mut f.tree.children[0]).unwrap();
    assert!(!matches!(
        editor_cursor(editor, true),
        cursor::State::Selection { .. }
    ));
    assert_eq!(f.clipboard.reads.get(), 0);
}

fn menu_key(
    key: keyboard::key::Named,
    code: keyboard::key::Code,
    modifiers: keyboard::Modifiers,
) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(key),
        modified_key: keyboard::Key::Named(key),
        physical_key: keyboard::key::Physical::Code(code),
        modifiers,
        location: keyboard::Location::Standard,
        text: None,
        repeat: false,
        wayland_keyboard: None,
    })
}

#[test]
fn keyboard_menu_opens_without_clipboard_read_and_owns_tab() {
    use keyboard::{
        Modifiers,
        key::{Code, Named},
    };

    for paste in [PasteMode::SingleLine, PasteMode::ExplicitSingleLine(1)] {
        let mut fixture = Fixture::with_value("", Access::Editable, paste);
        fixture.clipboard.value = "pasted".to_owned();
        editor_state_mut(&mut fixture.tree.children[0])
            .unwrap()
            .focus();
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        fixture.input.as_widget_mut().update(
            &mut fixture.tree,
            &menu_key(Named::F10, Code::F10, Modifiers::SHIFT),
            Layout::new(&fixture.node),
            mouse::Cursor::Unavailable,
            &fixture.renderer,
            &mut fixture.clipboard,
            &mut shell,
            &fixture.viewport,
        );
        assert!(shell.is_event_captured());
        assert!(messages.is_empty());
        assert_eq!(fixture.clipboard.reads.get(), 0);
        let state = fixture.tree.state.downcast_ref::<State>();
        assert!(state.anchor.is_some());
        // Paste is the only enabled row; Tab must stay inside the menu.
        assert!(state.keyboard_choice == Some(Action::Paste));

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
        for event in [
            menu_key(Named::Tab, Code::Tab, Modifiers::empty()),
            menu_key(Named::Tab, Code::Tab, Modifiers::SHIFT),
            menu_key(Named::Enter, Code::Enter, Modifiers::empty()),
        ] {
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
        }
        drop(overlay);
        assert_eq!(fixture.clipboard.reads.get(), 1);
        assert!(matches!(messages.as_slice(), [Message::Search(s)] if s == "pasted"));
        assert!(fixture.tree.state.downcast_ref::<State>().anchor.is_none());
        assert!(fixture.focused());
    }
}

#[test]
fn keyboard_menu_selection_skips_disabled_actions_in_both_directions() {
    let actions = Actions {
        paste: true,
        select_all: true,
        ..Actions::default()
    };
    assert!(actions.next(None, false) == Some(Action::Paste));
    assert!(actions.next(None, true) == Some(Action::SelectAll));
    assert!(actions.next(Some(Action::Paste), true) == Some(Action::SelectAll));
    assert!(actions.next(Some(Action::SelectAll), false) == Some(Action::Paste));
    assert!(Actions::default().next(None, false).is_none());
}
