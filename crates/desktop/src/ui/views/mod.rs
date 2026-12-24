pub(crate) const HISTORY_SEARCH: &str = "radiance-history-search";

mod history;
pub(crate) use history::{HISTORY_SCROLL, HistoryLabels, cells};

mod controls;
mod filters;
mod layout;
mod sidebar;
#[cfg(test)]
mod tests;
mod toolbar;

use crate::{
    app::{App, Message, SortColumn, StatusFilter},
    color,
    profile::formats::Category,
    ui::components::{animation_frames, hatched_rule},
    ui::{
        dialogs::{
            self,
            picker_icons::{self, Glyph},
        },
        presentation::transfer::{progress_snapshot, quota_label},
        style::{CONTROL_RADIUS, control_border, panel_pick_list, panel_pick_menu},
    },
};
pub(crate) use controls::control_style;
pub(super) use controls::short_label;
use controls::{IconPlacement, icon_control, labeled_control};
pub use controls::{action, flat_panel, flat_scrollbar, line};
use filters::{CompactChoice, compact_filters, history_sort_controls};
use iced::{
    Alignment, Element, Font, Length, Pixels, Theme,
    font::Weight,
    widget::{
        Button, Column, Row, Space, button, container, opaque, pick_list, responsive, row, rule,
        scrollable, stack, text, tooltip,
    },
};
use layout::download_view;
#[cfg(test)]
use radiance_desktop::i18n::Language;
use radiance_desktop::{i18n::Catalog, theme::Colors};
use sidebar::sidebar;
pub(crate) use toolbar::toolbar_labels;
use toolbar::{browser_button_visible, download_toolbar, narrow_toolbar};

pub const HEADING: Font = Font {
    weight: Weight::Light,
    ..Font::DEFAULT
};

/// The underlying view contains no floating dialogs. Settings is a separate
/// full-window surface; ordinary browser/history layouts supply their own base.
pub(crate) fn base_view(app: &App) -> Element<'_, Message> {
    let catalog = app.language.catalog();
    let colors = app.appearance.palette();
    if let Some(editor) = &app.settings {
        dialogs::settings::view(
            editor,
            catalog,
            colors,
            (app.site_rules(), app.site_settings_error()),
        )
    } else {
        download_view(app, catalog, colors)
    }
}

#[cfg(any(test, not(all(feature = "browser", target_os = "linux"))))]
pub fn view(app: &App) -> Element<'_, Message> {
    compose(app, base_view(app), std::convert::identity)
}

/// Place dialogs above the complete desktop, not within an individual panel.
/// Stable background layers preserve history/search state through modal transitions.
pub(crate) fn compose<'a, M: 'a>(
    app: &'a App,
    base: Element<'a, M>,
    map: impl Fn(Message) -> M + Copy + 'a,
) -> Element<'a, M> {
    let colors = app.appearance.palette();
    let mut dialogs: Vec<Element<'a, M>> = Vec::new();
    if let Some(prompt) = &app.delete_prompt {
        dialogs.push(opaque(
            dialogs::management::delete(
                &prompt.name,
                prompt.path.as_deref(),
                prompt.error,
                prompt.busy,
                app.language.clone(),
                colors,
            )
            .map(map),
        ));
    } else if let Some(prompt) = &app.replacement {
        dialogs.push(opaque(
            dialogs::management::replacement(
                prompt,
                app.language.clone(),
                colors,
                app.preferences.browser_enabled,
            )
            .map(map),
        ));
    } else if let Some(picker) = &app.picker {
        dialogs.push(opaque(
            dialogs::picker::view(picker, &app.language, colors).map(map),
        ));
    } else if let Some((draft, checking)) = app.dialog_draft() {
        let add = opaque(
            dialogs::add(
                draft,
                &app.preferences,
                app.category,
                app.language.clone(),
                colors,
                checking,
            )
            .map(map),
        );
        dialogs.push(dialogs::background(add, app.schedule_editor.is_some()));
        if let Some(form) = &app.schedule_editor {
            dialogs.push(opaque(
                dialogs::schedule::editor(form, app.schedule_editor_invalid, &app.language, colors)
                    .map(map),
            ));
        }
    } else if app.showing_scheduled {
        dialogs.push(opaque(
            dialogs::schedule::queue(
                &app.schedule_queue,
                &app.schedule_running,
                &app.schedule_labels,
                |job| {
                    (
                        app.scheduled_name(job),
                        app.site_credential_status(radiance_core::download::DownloadId(job.id)),
                    )
                },
                app.schedule_write_error,
                &app.language,
                colors,
            )
            .map(map),
        ));
    } else if let Some(entry) = app.progress_entry() {
        dialogs.push(opaque(
            dialogs::progress::view(progress_snapshot(app, entry), app.language.clone(), colors)
                .map(map),
        ));
    } else if app.showing_properties
        && let Some(entry) = app.selected_entry()
    {
        dialogs.push(opaque(
            dialogs::properties(
                entry,
                !app.active(),
                app.has_checkpoint(entry.transfer.id()),
                (app.original_link_feedback(), !app.source_action_pending()),
                app.language.clone(),
                app.preferences.units,
                colors,
            )
            .map(map),
        ));
    }
    let background = dialogs::background(base, !dialogs.is_empty());
    let layers: Element<'a, M> = stack(std::iter::once(background).chain(dialogs)).into();
    // Keep the queue/progress surface under the credential panel, blocking
    // both pointer events and keyboard traversal into all lower layers.
    let content = dialogs::background(layers, app.site_prompt.is_some());
    let mut stack = stack![content];
    if let Some(prompt) = &app.site_prompt {
        stack = stack.push(opaque(
            dialogs::credentials::prompt(prompt, app.language.clone(), colors).map(map),
        ));
    }
    stack
        .push(animation_frames(app.appearance.animating()).map(map))
        .into()
}
