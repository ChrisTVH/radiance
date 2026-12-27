//! Browser shortcut drafts and settings presentation.
use crate::{
    app::Message,
    color,
    ui::{
        dialogs::{
            controls::{ACTION_HEIGHT, ACTION_WIDTH},
            flat_input,
        },
        interaction::{Role, Semantic, control},
        views::control_style,
    },
};
use iced::{
    Alignment, Element, Length, Pixels,
    widget::{button, column, container, row, text},
};
use radiance_browser::{ShortcutAction, ShortcutSet};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};

use super::super::{
    Editor,
    controls::{heading, label},
};

#[derive(Clone, Debug)]
pub enum ShortcutEdit {
    Binding(ShortcutAction, String),
    Apply,
    Defaults,
}

#[derive(Clone)]
pub(crate) struct ShortcutEditor {
    draft: Vec<String>,
    restoring_defaults: bool,
    explicitly_disabled: [bool; ShortcutAction::ALL.len()],
}

impl ShortcutEditor {
    pub(crate) fn new(active: &ShortcutSet) -> Self {
        Self {
            draft: active.draft(),
            restoring_defaults: false,
            explicitly_disabled: [false; ShortcutAction::ALL.len()],
        }
    }

    pub(crate) fn edit(&mut self, action: ShortcutAction, value: String) {
        // Allow incomplete or conflicting combinations while keeping pasted
        // drafts bounded. The model validates the entire map before any write.
        if value.len() <= 128 {
            let index = action.index();
            if value.trim().is_empty() {
                // Typing and then clearing an already suppressed default is
                // an explicit disable, not merely an unchanged empty field.
                self.explicitly_disabled[index] |= !self.draft[index].trim().is_empty();
            } else {
                self.explicitly_disabled[index] = false;
            }
            self.draft[index] = value;
        }
    }

    pub(crate) fn reset(&mut self, bindings: &ShortcutSet) {
        self.draft = bindings.draft();
        self.restoring_defaults = false;
        self.explicitly_disabled.fill(false);
    }

    pub(crate) fn restore_defaults(&mut self) {
        self.reset(&ShortcutSet::default());
        self.restoring_defaults = true;
    }

    pub(crate) fn restoring_defaults(&self) -> bool {
        self.restoring_defaults
    }

    pub(crate) fn explicitly_disabled(&self) -> Vec<ShortcutAction> {
        ShortcutAction::ALL
            .into_iter()
            .filter(|action| self.explicitly_disabled[action.index()])
            .collect()
    }

    pub(crate) fn candidate(&self) -> Option<ShortcutSet> {
        ShortcutSet::from_draft(&self.draft)
    }

    pub(crate) fn binding(&self, action: ShortcutAction) -> &str {
        &self.draft[action.index()]
    }

    pub(crate) fn dirty(&self, active: &ShortcutSet) -> bool {
        self.restoring_defaults
            || self.explicitly_disabled.iter().any(|flag| *flag)
            || ShortcutAction::ALL
                .iter()
                .any(|&action| self.binding(action) != active.binding(action))
    }
}

pub(in crate::ui::dialogs::settings) const SHORTCUT_SECTION: &str =
    "radiance.browser-shortcuts.section";

pub(in crate::ui::dialogs::settings) fn field_id(action: ShortcutAction) -> String {
    format!("radiance.browser-shortcuts.field.{}", action.index())
}

pub(super) fn view<'a>(
    editor: &'a Editor,
    catalog: &Catalog,
    colors: Colors,
    width: f32,
) -> Element<'a, Message> {
    let draft = &editor.shortcut_draft;
    let defaults = ShortcutSet::default();
    let mut controls = column![
        heading(catalog.browser_shortcuts.clone()).wrapping(text::Wrapping::WordOrGlyph),
        text(catalog.browser_shortcuts_hint.clone())
            .size(13)
            .line_height(Pixels(19.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
    ]
    .spacing(8)
    .width(Length::Fill);

    // Keep the original translation array's schema stable. Existing custom
    // language files inherit the new scalar labels from their base catalog.
    let action_labels: &[_; ShortcutAction::ZoomIn.index()] = &catalog.browser_shortcut_actions;
    for action in ShortcutAction::ALL {
        let action_label = match action {
            ShortcutAction::ZoomIn => &catalog.browser_shortcut_zoom_in,
            ShortcutAction::ZoomOut => &catalog.browser_shortcut_zoom_out,
            ShortcutAction::ZoomReset => &catalog.browser_shortcut_zoom_reset,
            _ => &action_labels[action.index()],
        };
        let name = label(action_label.clone())
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph);
        let value = draft.binding(action);
        let input = super::super::super::described_input(
            flat_input(catalog.browser_shortcut_disabled.as_ref(), value, colors)
                .width(Length::Fill)
                .on_input(move |value| {
                    Message::SettingsBrowserShortcut(ShortcutEdit::Binding(action, value))
                }),
            field_id(action),
            action_label.as_ref(),
            value,
            catalog,
            colors,
        );
        // At an enlarged UI scale, prefer stacked rows over clipped labels or
        // equally narrow binding fields. The settings page owns the scroll.
        let row: Element<'a, Message> = if width >= 460.0 {
            row![
                container(name).width(Length::FillPortion(1)),
                container(input).width(Length::FillPortion(2)),
            ]
            .align_y(Alignment::Center)
            .spacing(8)
            .into()
        } else {
            column![name, input].spacing(3).width(Length::Fill).into()
        };
        controls = controls.push(row);
    }

    let valid = draft.candidate().is_some();
    let dirty = draft.dirty(&editor.values.browser_shortcuts);
    let apply = (valid && dirty).then_some(Message::SettingsBrowserShortcut(ShortcutEdit::Apply));
    let reset = (ShortcutAction::ALL
        .into_iter()
        .any(|action| draft.binding(action) != defaults.binding(action))
        || draft.explicitly_disabled.iter().any(|flag| *flag))
    .then_some(Message::SettingsBrowserShortcut(ShortcutEdit::Defaults));
    if !valid {
        controls = controls.push(
            text(catalog.browser_shortcuts_invalid.clone())
                .size(13)
                .color(color(colors.error))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    } else if dirty {
        controls = controls.push(
            text(catalog.browser_shortcuts_pending.clone())
                .size(13)
                .color(color(colors.muted))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    controls = controls.push(
        row![
            action_button(
                "settings.browser.shortcuts.defaults",
                catalog.browser_shortcuts_defaults.clone(),
                reset,
                colors
            ),
            action_button(
                "settings.browser.shortcuts.apply",
                catalog.browser_shortcuts_apply.clone(),
                apply,
                colors
            ),
        ]
        .spacing(6)
        .wrap(),
    );
    container(controls)
        .id(SHORTCUT_SECTION)
        .width(Length::Fill)
        .into()
}

// Keep standard-sized buttons for built-in labels, but allow custom translations
// to wrap to as many lines as needed inside the compact options scroller.
fn action_button(
    id: &'static str,
    label: LocalizedText,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    const LINE_HEIGHT: f32 = 20.0;
    let button = button(
        text(label.clone())
            .size(15)
            .line_height(Pixels(LINE_HEIGHT))
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(ACTION_WIDTH)
    .padding([(ACTION_HEIGHT - LINE_HEIGHT) / 2.0, 0.0])
    .style(move |_, state| control_style(colors, state, false));
    control(
        button,
        action,
        Semantic::new(id, Role::Button, label.as_ref()),
        colors,
    )
}
