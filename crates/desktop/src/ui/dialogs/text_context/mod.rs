//! Context actions for text inputs, using Iced's existing editor and clipboard.

use crate::{app::Message, color};
use iced::advanced::widget::operation::TextInput as _;
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, clipboard, layout, mouse, overlay, renderer, text,
        widget::{Operation, Tree, tree},
    },
    alignment, keyboard,
    widget::text_input::{self, Value, cursor},
};
use radiance_desktop::{i18n::Language, theme::Colors};
mod menu;
mod shortcuts;
#[cfg(test)]
mod tests;
mod widget;
use menu::Menu;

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
