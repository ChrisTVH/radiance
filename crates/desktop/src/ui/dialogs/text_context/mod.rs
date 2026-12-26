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
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};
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

#[derive(Default)]
enum PasteMode<M = Message> {
    #[default]
    SingleLine,
    ExplicitSingleLine(u64),
    BatchLinks(fn(String) -> M),
}

impl<M> PasteMode<M> {
    fn owner(&self) -> Option<u64> {
        match self {
            Self::ExplicitSingleLine(id) => Some(*id),
            _ => None,
        }
    }
    fn accepts(&self, text: &str) -> bool {
        match self {
            Self::SingleLine | Self::ExplicitSingleLine(_) => text.chars().any(|c| !c.is_control()),
            Self::BatchLinks(_) => text.chars().any(|c| !c.is_control() && !c.is_whitespace()),
        }
    }

    fn read(&self, clipboard: &dyn Clipboard) -> Option<String> {
        clipboard
            .read(clipboard::Kind::Standard)
            .filter(|text| self.accepts(text))
    }
}

pub(crate) fn text_context<'a>(
    input: impl Into<Element<'a, Message>>,
    value: &str,
    catalog: &Catalog,
    colors: Colors,
    access: Access,
) -> Element<'a, Message> {
    context(input, value, catalog, colors, access, PasteMode::SingleLine)
}

/// Browser chrome never inspects the system clipboard to open a menu.
/// It reads Standard once, after the user explicitly selects Paste.
#[cfg(all(feature = "browser", target_os = "linux"))]
pub(crate) fn browser_address_context<'a, M: 'a>(
    owner: u64,
    input: impl Into<Element<'a, M>>,
    value: &str,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, M> {
    context(
        input,
        value,
        catalog,
        colors,
        Access::Editable,
        PasteMode::ExplicitSingleLine(owner),
    )
}

pub(super) fn batch_link_context<'a>(
    input: text_input::TextInput<'a, Message>,
    value: &str,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    context(
        input,
        value,
        catalog,
        colors,
        Access::Editable,
        PasteMode::BatchLinks(Message::BatchPasteFromMenu),
    )
}

fn context<'a, M: 'a>(
    input: impl Into<Element<'a, M>>,
    value: &str,
    catalog: &Catalog,
    colors: Colors,
    access: Access,
    paste: PasteMode<M>,
) -> Element<'a, M> {
    Element::new(TextContext {
        input: input.into(),
        labels: Action::ALL.map(|action| action.label(catalog)),
        colors,
        access,
        paste,
        has_text: !value.is_empty(),
    })
}

struct TextContext<'a, M> {
    input: Element<'a, M>,
    labels: [LocalizedText; 4],
    colors: Colors,
    access: Access,
    paste: PasteMode<M>,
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
    owner: Option<u64>,
    anchor: Option<Point>,
    hovered: Option<Action>,
    keyboard_choice: Option<Action>,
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

    /// Step through enabled entries without inspecting the clipboard.
    fn next(&self, current: Option<Action>, previous: bool) -> Option<Action> {
        let count = Action::ALL.len();
        let start = current
            .and_then(|action| {
                Action::ALL
                    .iter()
                    .position(|candidate| *candidate == action)
            })
            .unwrap_or_else(|| if previous { 0 } else { count - 1 });
        (1..=count).find_map(|step| {
            let index = if previous {
                (start + count - step) % count
            } else {
                (start + step) % count
            };
            let action = Action::ALL[index];
            self.enabled(action).then_some(action)
        })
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

    fn label(self, catalog: &Catalog) -> LocalizedText {
        match self {
            Self::Cut => catalog.ui_text_cut.clone(),
            Self::Copy => catalog.ui_text_copy.clone(),
            Self::Paste => catalog.ui_text_paste.clone(),
            Self::SelectAll => catalog.ui_text_select_all.clone(),
        }
    }

    fn shortcut(self) -> (&'static str, &'static str) {
        let key = match self {
            Self::Cut => "X",
            Self::Copy => "C",
            Self::Paste => "V",
            Self::SelectAll => "A",
        };
        (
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
