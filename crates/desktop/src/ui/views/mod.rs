mod history;
pub(crate) use history::{HISTORY_SCROLL, HistoryLabels, cells};

use crate::{
    app::{App, Message, SortColumn, StatusFilter},
    color,
    profile::formats::Category,
    ui::components::{animation_frames, hatched_rule},
    ui::{
        dialogs::{self, picker_icons::Glyph},
        presentation::transfer::{progress_snapshot, quota_label},
        style::{CONTROL_RADIUS, control_border, flat_pick_list},
    },
};
use iced::{
    Alignment, Element, Font, Length, Pixels, Theme,
    font::Weight,
    widget::{
        Button, Column, Row, Space, button, column, container, opaque, pick_list, responsive, row,
        rule, scrollable, stack, text, tooltip,
    },
};
use radiance_desktop::{
    i18n::{Catalog, Language},
    theme::Colors,
};

pub const HEADING: Font = Font {
    weight: Weight::Light,
    ..Font::DEFAULT
};

pub fn view(app: &App) -> Element<'_, Message> {
    let catalog = app.language.catalog();
    let colors = app.appearance.palette();
    let sound_picker = app
        .picker
        .as_ref()
        .filter(|picker| app.settings.is_some() && picker.purpose.chooses_sound());
    let base = if let Some(editor) = &app.settings {
        let settings = dialogs::settings::view(
            editor,
            catalog,
            colors,
            (app.site_rules(), app.site_settings_error()),
        );
        // Preserve the accordion and scroll tree while the WAV picker owns input.
        let mut layers = stack![dialogs::credentials::background(
            settings,
            sound_picker.is_some()
        )];
        if let Some(picker) = sound_picker {
            layers = layers.push(opaque(dialogs::picker::view(picker, app.language, colors)));
        }
        layers.into()
    } else {
        download_view(app, catalog, colors)
    };
    let content = if let Some(prompt) = &app.delete_prompt {
        stack([
            base,
            opaque(dialogs::management::delete(
                &prompt.name,
                prompt.path.as_deref(),
                prompt.error,
                prompt.busy,
                app.language,
                colors,
            )),
        ])
        .into()
    } else if let Some(prompt) = &app.replacement {
        stack([
            base,
            opaque(dialogs::management::replacement(
                prompt,
                app.language,
                colors,
            )),
        ])
        .into()
    } else if let Some(picker) = app.picker.as_ref().filter(|_| sound_picker.is_none()) {
        stack([
            base,
            opaque(dialogs::picker::view(picker, app.language, colors)),
        ])
        .into()
    } else if let Some(draft) = &app.draft {
        let add = opaque(dialogs::add(
            draft,
            &app.preferences,
            app.category,
            app.language,
            colors,
        ));
        if let Some(form) = &app.schedule_editor {
            stack([
                base,
                add,
                opaque(dialogs::schedule::editor(
                    form,
                    app.schedule_editor_invalid,
                    app.language,
                    colors,
                )),
            ])
            .into()
        } else {
            stack([base, add]).into()
        }
    } else if app.showing_scheduled {
        stack([
            base,
            opaque(dialogs::schedule::queue(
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
                app.language,
                colors,
            )),
        ])
        .into()
    } else if let Some(entry) = app.progress_entry() {
        stack([
            base,
            opaque(dialogs::progress::view(
                progress_snapshot(app, entry),
                app.language,
                colors,
            )),
        ])
        .into()
    } else if app.showing_properties
        && let Some(entry) = app.selected_entry()
    {
        stack([
            base,
            opaque(dialogs::properties(
                entry,
                !app.active(),
                app.has_checkpoint(entry.transfer.id()),
                (app.original_link_feedback(), !app.source_action_pending()),
                app.language,
                app.preferences.units,
                colors,
            )),
        ])
        .into()
    } else {
        base
    };
    let content = dialogs::credentials::background(content, app.site_prompt.is_some());
    // Keep the queue/progress surface under the credential panel. Changes
    // to its model must not replace the foreground while authenticating.
    let content = if let Some(prompt) = &app.site_prompt {
        stack([
            content,
            opaque(dialogs::credentials::prompt(prompt, app.language, colors)),
        ])
        .into()
    } else {
        content
    };
    stack([content, animation_frames(app.appearance.animating())]).into()
}

pub(crate) fn toolbar_labels(catalog: &Catalog) -> [&'static str; 4] {
    [
        catalog.pause,
        catalog.resume,
        if std::ptr::eq(catalog, Language::Spanish.catalog()) {
            "Eliminar"
        } else {
            "Delete"
        },
        catalog.properties,
    ]
}

fn toolbar_message(index: usize, app: &App) -> Option<Message> {
    match index {
        0 if app.can_pause() => Some(Message::Pause),
        1 if app.can_resume() => Some(Message::Resume),
        2 if app.can_delete() => Some(Message::ShowDelete),
        3 if !app.has_modal() && app.selected_entry().is_some() => Some(Message::ShowProperties),
        _ => None,
    }
}

fn toolbar_actions(
    app: &App,
    catalog: &Catalog,
    colors: Colors,
    narrow: bool,
) -> Vec<Element<'static, Message>> {
    let labels = toolbar_labels(catalog);
    let layout = app.preferences.history_layout;
    let mut buttons = Vec::with_capacity(4);
    let mut hidden = Vec::new();
    for (index, label) in labels.into_iter().enumerate() {
        let message = toolbar_message(index, app);
        if layout.action(index) {
            let button = if narrow {
                // Preserve room for history at compact widths even when
                // the system font makes a translated action label wider.
                button(short_label(label))
                    .width(Length::FillPortion(1))
                    .height(24)
                    .padding([2, 5])
                    .style(move |_, state| control_style(colors, state, false))
            } else {
                action(label, colors, false)
            };
            buttons.push(button.on_press_maybe(message).into());
        } else if message.is_some() {
            hidden.push(CompactChoice(index, label));
        }
    }
    if !hidden.is_empty() {
        buttons.push(
            pick_list(
                hidden,
                None::<CompactChoice<usize, &'static str>>,
                |choice| match choice.0 {
                    0 => Message::Pause,
                    1 => Message::Resume,
                    2 => Message::ShowDelete,
                    _ => Message::ShowProperties,
                },
            )
            .placeholder(if app.language == Language::Spanish {
                "Más"
            } else {
                "More"
            })
            .text_size(15)
            .style(flat_pick_list)
            .padding([2, 5])
            .width(if narrow {
                Length::FillPortion(1)
            } else {
                Length::Shrink
            })
            .into(),
        );
    }
    buttons
}

fn download_toolbar<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let brand = row![
        text("Radiance")
            .font(HEADING)
            .size(42)
            .line_height(Pixels(52.0))
            .color(color(colors.text)),
        container(
            text(radiance_http::BUILD_VERSION)
                .size(13)
                .line_height(Pixels(16.0))
                .color(color(colors.muted)),
        )
        .padding(iced::Padding {
            bottom: 7.0,
            ..iced::Padding::ZERO
        }),
    ]
    .spacing(9)
    .align_y(Alignment::End);
    let mut actions = toolbar_actions(app, catalog, colors, false);
    actions.push(icon_control(
        Glyph::LinkAdd,
        catalog.add_url.to_owned(),
        (!app.has_modal()).then_some(Message::ShowAdd),
        false,
        colors,
        IconPlacement::Toolbar { narrow: false },
    ));
    if compact {
        column![brand, row(actions).spacing(4).wrap().vertical_spacing(2)]
            .spacing(3)
            .into()
    } else {
        row![brand, Space::new().width(Length::Fill)]
            .extend(actions)
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
    }
}

fn download_view<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |size| download_layout(app, catalog, colors, size.width < 640.0)).into()
}

fn download_layout<'a>(
    app: &'a App,
    catalog: &'static Catalog,
    colors: Colors,
    narrow: bool,
) -> Element<'a, Message> {
    let toolbar = if narrow {
        narrow_toolbar(app, catalog, colors)
    } else {
        responsive(move |size| download_toolbar(app, catalog, colors, size.width < 780.0))
            .height(Length::Shrink)
            .into()
    };
    let top = column![toolbar, hatched_rule(colors)].spacing(if narrow { 2 } else { 16 });

    let quota_notice = app
        .connection_notice()
        .and_then(|value| quota_label(value, app.language));
    let status = quota_notice.unwrap_or_else(|| {
        if app.engine != crate::runtime::worker::Engine::Real {
            catalog.demo_session
        } else if app.history_is_local() {
            catalog.local_history
        } else {
            catalog.session
        }
    });
    let scheduled: Element<'static, Message> = if app.schedule_queue.is_empty() {
        Space::new().width(0).into()
    } else {
        action(
            if app.language == Language::Spanish {
                "Cola"
            } else {
                "Queue"
            },
            colors,
            false,
        )
        .padding(if narrow { [2, 4] } else { [6, 10] })
        .on_press_maybe((!app.has_modal()).then_some(Message::ShowScheduled))
        .into()
    };
    let footer = row![
        container(short_label(status))
            .width(Length::Fill)
            .style(move |_| container::Style {
                text_color: Some(color(if quota_notice.is_some() {
                    colors.warning
                } else {
                    colors.muted
                })),
                ..container::Style::default()
            }),
        scheduled,
        action(catalog.settings, colors, false)
            .padding(if narrow { [2, 6] } else { [6, 10] })
            .on_press_maybe((!app.has_modal()).then_some(Message::Preferences)),
    ]
    .spacing(if narrow { 3 } else { 12 })
    .align_y(Alignment::Center);

    // Keep the history scroll subtree at a stable index across the breakpoint.
    let sidebar: Element<'_, Message> = if narrow {
        Space::new().width(0).into()
    } else {
        sidebar(app, catalog, colors)
    };
    let divider: Element<'_, Message> = if narrow {
        Space::new().width(0).into()
    } else {
        rule::vertical(4)
            .style(move |theme| rule::Style {
                color: color(colors.bar),
                snap: true,
                ..rule::default(theme)
            })
            .into()
    };
    let filters: Element<'_, Message> = if narrow {
        compact_filters(app, catalog, colors)
    } else {
        Space::new().height(0).into()
    };
    // Row::push and Column::push omit zero-sized children. Retain these
    // placeholders explicitly so a compact resize keeps the scroll state.
    let main = Row::from_vec(vec![
        sidebar,
        divider,
        history::view(app, catalog, colors, narrow),
    ])
    .width(Length::Fill)
    .height(Length::Fill);
    let body = Column::from_vec(vec![filters, main.into()])
        .width(Length::Fill)
        .height(Length::Fill);
    container(
        top.push(body)
            .push(footer)
            .spacing(if narrow { 3 } else { 16 }),
    )
    .padding(if narrow { [5, 8] } else { [20, 26] })
    .width(Length::Fill)
    .height(Length::Fill)
    // Materialize the backdrop as a full-window primitive. Software renderers
    // must redraw it together with every themed widget, not just damaged rows.
    .style(move |_| container::Style::default().background(color(colors.background)))
    .into()
}

fn narrow_toolbar(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let heading = row![
        text("Radiance")
            .font(HEADING)
            .size(23)
            .line_height(Pixels(28.0))
            .color(color(colors.text)),
        container(short_label(radiance_http::BUILD_VERSION))
            .width(Length::Fill)
            .style(move |_| container::Style::default().color(color(colors.muted))),
        icon_control(
            Glyph::LinkAdd,
            catalog.add_url.to_owned(),
            (!app.has_modal()).then_some(Message::ShowAdd),
            false,
            colors,
            IconPlacement::Toolbar { narrow: true },
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(6);

    let actions = row(toolbar_actions(app, catalog, colors, true)).spacing(3);
    column![heading, actions].spacing(1).into()
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct CompactChoice<T, L>(T, L);

impl<T, L: AsRef<str>> std::fmt::Display for CompactChoice<T, L> {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str(self.1.as_ref())
    }
}

fn category_choices(app: &App, catalog: &Catalog) -> Vec<CompactChoice<Option<Category>, String>> {
    std::iter::once(None)
        .chain(Category::ALL.into_iter().map(Some))
        .enumerate()
        .map(|(i, category)| {
            let label = category
                .map(|category| &app.preferences.rule(category).name)
                .filter(|name| !name.is_empty())
                .map_or_else(|| catalog.categories[i].to_owned(), Clone::clone);
            CompactChoice(category, label)
        })
        .collect()
}

fn compact_filters(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let spanish = app.language == Language::Spanish;
    let statuses = StatusFilter::ALL
        .into_iter()
        .zip(if spanish {
            ["Todas", "Pendientes", "Finalizadas"]
        } else {
            ["All status", "Unfinished", "Finished"]
        })
        .map(|(filter, label)| CompactChoice(filter, label))
        .collect::<Vec<_>>();
    let categories = category_choices(app, catalog);
    let status = statuses
        .iter()
        .copied()
        .find(|choice| choice.0 == app.filter);
    let category = categories
        .iter()
        .find(|choice| choice.0 == app.category)
        .cloned();
    let [order, direction] = history_sort_controls(app, colors);
    row![
        pick_list(statuses, status, |choice| Message::Filter(choice.0))
            .style(flat_pick_list)
            .padding([3, 4])
            .handle(iced::widget::pick_list::Handle::Arrow {
                size: Some(10.0.into())
            })
            .text_size(13)
            .width(Length::FillPortion(1)),
        pick_list(categories, category, |choice| Message::Category(choice.0))
            .style(flat_pick_list)
            .padding([3, 4])
            .handle(iced::widget::pick_list::Handle::Arrow {
                size: Some(10.0.into())
            })
            .text_size(13)
            .width(Length::FillPortion(1)),
        order,
        direction,
    ]
    .spacing(3)
    .align_y(Alignment::Center)
    .into()
}

fn history_sort_controls(app: &App, colors: Colors) -> [Element<'static, Message>; 2] {
    let spanish = app.language == Language::Spanish;
    let orders = [
        SortColumn::Name,
        SortColumn::Type,
        SortColumn::Size,
        SortColumn::Status,
        SortColumn::LastAttempt,
        SortColumn::Description,
    ]
    .into_iter()
    .zip(if spanish {
        ["Nombre", "Tipo", "Tamaño", "Estado", "Fecha", "Notas"]
    } else {
        ["Name", "Type", "Size", "Status", "Date", "Notes"]
    })
    .map(|(order, label)| CompactChoice(order, label))
    .collect::<Vec<_>>();
    let order = orders.iter().copied().find(|choice| choice.0 == app.sort);
    [
        pick_list(orders, order, |choice| Message::Sort(choice.0))
            .style(flat_pick_list)
            .padding([3, 4])
            .handle(iced::widget::pick_list::Handle::Arrow {
                size: Some(10.0.into()),
            })
            .text_size(13)
            .width(Length::FillPortion(1))
            .into(),
        action(if app.descending { "↓" } else { "↑" }, colors, false)
            .padding([1, 4])
            .on_press_maybe((!app.has_modal()).then_some(Message::Sort(app.sort)))
            .into(),
    ]
}

pub(super) fn short_label(value: &str) -> Element<'static, Message> {
    dialogs::marquee::history_cell(dialogs::marquee::history_cell_text(value))
}

pub fn action(label: &'static str, colors: Colors, primary: bool) -> Button<'static, Message> {
    button(
        text(label)
            .size(if primary { 21 } else { 15 })
            .line_height(Pixels(if primary { 26.0 } else { 20.0 })),
    )
    .padding([6, 10])
    .style(move |_, state| control_style(colors, state, false))
}

pub(crate) fn control_style(
    colors: Colors,
    state: button::Status,
    selected: bool,
) -> button::Style {
    let (text_color, background) = match (selected, state) {
        (_, button::Status::Disabled) => (colors.muted, None),
        (true, button::Status::Hovered | button::Status::Pressed) => {
            (colors.on_selected, Some(colors.selected_hover))
        }
        (true, button::Status::Active) => (colors.on_selected, Some(colors.selected)),
        (false, button::Status::Hovered | button::Status::Pressed) => (colors.action_hover, None),
        (false, button::Status::Active) => (colors.action, None),
    };
    button::Style {
        text_color: color(text_color),
        background: background.map(|rgb| color(rgb).into()),
        border: control_border(iced::Color::TRANSPARENT, 0.0),
        snap: true,
        ..button::Style::default()
    }
}

pub fn flat_panel(colors: Colors) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color(colors.panel).into()),
        snap: true,
        ..container::Style::default()
    }
}

pub fn flat_scrollbar(colors: Colors) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |theme, status| {
        let mut style = scrollable::default(theme, status);
        for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
            rail.border.radius = CONTROL_RADIUS.into();
            rail.scroller.border.radius = CONTROL_RADIUS.into();
            rail.background = Some(color(colors.background).into());
            let highlighted = matches!(
                status,
                scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
            );
            rail.scroller.background =
                color(if highlighted { colors.bar } else { colors.rule }).into();
        }
        style.auto_scroll.border.radius = CONTROL_RADIUS.into();
        style.auto_scroll.shadow = iced::Shadow::default();
        style
    }
}

pub fn line(colors: Colors) -> rule::Rule<'static> {
    rule::horizontal(1).style(move |theme| rule::Style {
        color: color(colors.rule),
        snap: true,
        ..rule::default(theme)
    })
}

#[derive(Clone, Copy)]
enum IconPlacement {
    Toolbar { narrow: bool },
    Rail,
}

fn icon_control(
    glyph: Glyph,
    label: String,
    message: Option<Message>,
    selected: bool,
    colors: Colors,
    placement: IconPlacement,
) -> Element<'static, Message> {
    let (width, height, size, position) = match placement {
        IconPlacement::Toolbar { narrow: false } => (48, 40, 24.0, tooltip::Position::Bottom),
        IconPlacement::Toolbar { narrow: true } => (48, 28, 20.0, tooltip::Position::Bottom),
        IconPlacement::Rail => (38, 34, 22.0, tooltip::Position::Right),
    };
    let control = button(container(glyph.text(size)).center(Length::Fill))
        .width(width)
        .height(height)
        .padding(0)
        .style(move |_, state| control_style(colors, state, selected))
        .on_press_maybe(message);
    labeled_control(control, label, position, colors)
}

fn labeled_control(
    control: impl Into<Element<'static, Message>>,
    label: String,
    position: tooltip::Position,
    colors: Colors,
) -> Element<'static, Message> {
    tooltip(
        control,
        text(label).size(13).color(color(colors.text)),
        position,
    )
    .gap(5)
    .padding(6)
    .style(move |_| container::Style {
        background: Some(color(colors.background).into()),
        border: control_border(color(colors.rule), 1.0),
        snap: true,
        ..container::Style::default()
    })
    .into()
}

fn status_glyph(filter: StatusFilter) -> Glyph {
    match filter {
        StatusFilter::All => Glyph::AllDownloads,
        StatusFilter::Unfinished => Glyph::Unfinished,
        StatusFilter::Finished => Glyph::Finished,
    }
}

fn category_glyph(category: Option<Category>) -> Glyph {
    match category {
        None => Glyph::AllTypes,
        Some(Category::Archive) => Glyph::Archive,
        Some(Category::Document) => Glyph::Document,
        Some(Category::Music) => Glyph::Music,
        Some(Category::Program) => Glyph::Program,
        Some(Category::Video) => Glyph::Video,
        Some(Category::Other) => Glyph::Other,
    }
}

fn sidebar(app: &App, catalog: &'static Catalog, colors: Colors) -> Element<'static, Message> {
    let mut statuses = Column::new()
        .spacing(3)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    for (i, filter) in StatusFilter::ALL.into_iter().enumerate() {
        statuses = statuses.push(icon_control(
            status_glyph(filter),
            catalog.statuses[i].to_owned(),
            (!app.has_modal()).then_some(Message::Filter(filter)),
            app.filter == filter,
            colors,
            IconPlacement::Rail,
        ));
    }

    let mut categories = Column::new()
        .spacing(3)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    for CompactChoice(category, label) in category_choices(app, catalog) {
        categories = categories.push(icon_control(
            category_glyph(category),
            label,
            (!app.has_modal()).then_some(Message::Category(category)),
            app.category == category,
            colors,
            IconPlacement::Rail,
        ));
    }

    let menu = column![statuses, container(line(colors)).width(32), categories]
        .spacing(9)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    container(
        scrollable(menu)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(4)
                    .scroller_width(4)
                    .margin(1),
            ))
            .style(flat_scrollbar(colors)),
    )
    .padding([10, 6])
    .width(62)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::history::{history_cells, history_row_style};
    use super::*;
    use crate::{app::Entry, ui::presentation::transfer::transfer_estimates};
    use radiance_core::download::{Command, Download, DownloadId, Event};
    use radiance_desktop::i18n::ByteUnits;
    use radiance_desktop::theme::Appearance;
    use std::time::SystemTime;

    #[test]
    fn compact_and_sidebar_filters_keep_custom_names_and_category_ids() {
        let mut app = App::with_profile(
            crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
            None,
        );
        app.preferences.rule_mut(Category::Archive).name = "Mis paquetes".to_owned();
        for language in [Language::Spanish, Language::English] {
            let catalog = language.catalog();
            let choices = category_choices(&app, catalog);
            assert_eq!(choices[0].1, catalog.categories[0]);
            assert!(
                choices
                    .iter()
                    .any(|c| c.0 == Some(Category::Archive) && c.to_string() == "Mis paquetes")
            );
        }
    }

    #[test]
    fn compact_icon_rail_keeps_all_filters_clickable_and_exposes_hover_labels() {
        use iced::{
            Event, Point, Rectangle, Renderer, Size, Vector,
            advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        let mut app = App::with_profile(
            crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
            None,
        );
        app.preferences.rule_mut(Category::Archive).name = "Mis paquetes".to_owned();
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let viewport = Rectangle::with_size(Size::new(1110.0, 520.0));
        let mut element = sidebar(&app, Language::Spanish.catalog(), app.appearance.palette());
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let root = Layout::new(&node);
        assert!(root.bounds().width <= 64.0);
        let menu = root.child(0).child(0);
        let statuses = menu.child(0);
        let categories = menu.child(2);
        assert_eq!(statuses.children().count(), StatusFilter::ALL.len());
        assert_eq!(categories.children().count(), Category::ALL.len() + 1);
        let expected = StatusFilter::ALL.into_iter().map(Message::Filter).chain(
            std::iter::once(None)
                .chain(Category::ALL.into_iter().map(Some))
                .map(Message::Category),
        );
        for (control, expected) in statuses
            .children()
            .chain(categories.children())
            .zip(expected)
        {
            let bounds = control.bounds();
            assert!(bounds.width >= 36.0 && bounds.height >= 32.0, "{bounds:?}");
            let cursor = mouse::Cursor::Available(Point::new(
                bounds.x + bounds.width / 2.0,
                bounds.y + bounds.height / 2.0,
            ));
            let mut messages = Vec::new();
            for event in [
                Event::Window(iced::window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                )),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                widget.update(
                    &mut tree,
                    &event,
                    Layout::new(&node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
            }
            assert!(
                widget
                    .overlay(
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        &viewport,
                        Vector::ZERO,
                    )
                    .is_some(),
                "filter has no tooltip at {bounds:?}"
            );
            assert!(
                messages
                    .into_iter()
                    .any(|actual| match (&actual, &expected) {
                        (Message::Filter(a), Message::Filter(b)) => a == b,
                        (Message::Category(a), Message::Category(b)) => a == b,
                        _ => false,
                    }),
                "filter action missing at {bounds:?}"
            );
        }
    }

    #[test]
    fn a_short_icon_rail_can_scroll_to_its_last_filter() {
        use iced::{
            Event, Font, Point, Rectangle, Renderer, Size, Vector,
            advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        let app = App::with_profile(
            crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
            None,
        );
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let size = Size::new(740.0, 170.0);
        let viewport = Rectangle::with_size(size);
        let mut rail = sidebar(&app, Language::Spanish.catalog(), app.appearance.palette());
        let widget = rail.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        let layout = Layout::new(&node);
        let scroll = layout.child(0);
        let menu = scroll.child(0);
        let last = menu.child(2).children().last().unwrap().bounds();
        let offset = menu.bounds().height - scroll.bounds().height;
        assert!(last.y > viewport.height && offset > 0.0);
        let point = Point::new(last.center_x(), last.center_y() - offset);
        assert!(scroll.bounds().contains(point));
        let cursor = mouse::Cursor::Available(point);
        let mut messages = Vec::new();
        for event in [
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -1000.0 },
            }),
            Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            widget.update(
                &mut tree,
                &event,
                layout,
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert!(matches!(
            messages.as_slice(),
            [Message::Category(Some(Category::Other))]
        ));
        let mut overlay = widget
            .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
            .expect("scrolled filter tooltip");
        let node = overlay.as_overlay_mut().layout(&renderer, size);
        fn visible_hint(node: &layout::Node, viewport: Rectangle, after: f32) -> bool {
            let b = node.bounds();
            (b.x >= after
                && b.width > 20.0
                && b.height > 8.0
                && b.x + b.width <= viewport.width + 0.01
                && b.y >= 0.0
                && b.y + b.height <= viewport.height + 0.01)
                || node
                    .children()
                    .iter()
                    .any(|child| visible_hint(child, viewport, after))
        }
        assert!(visible_hint(&node, viewport, last.x + last.width));
    }

    #[test]
    fn compact_download_toolbar_keeps_all_actions_at_their_clickable_width() {
        use iced::{
            Renderer, Size,
            advanced::{layout, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        let app = App::with_profile(
            crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
            None,
        );
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let catalog = Language::Spanish.catalog();
        for width in [380.0, 588.0] {
            let mut toolbar = download_toolbar(&app, catalog, app.appearance.palette(), true);
            let mut tree = Tree::new(toolbar.as_widget());
            let geometry = toolbar.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 300.0)),
            );
            let actions = &geometry.children()[1];
            assert_eq!(actions.children().len(), 5);
            for button in actions.children() {
                assert!(button.size().width >= 48.0, "{:?}", button.bounds());
                assert!(
                    button.bounds().x + button.size().width <= width,
                    "{:?}",
                    button.bounds()
                );
                assert!(button.bounds().y + button.size().height <= actions.size().height);
            }
        }
    }

    #[test]
    fn enlarged_text_keeps_history_and_primary_controls_reachable() {
        use iced::{
            Event, Point, Rectangle, Renderer, Size,
            advanced::{Layout, Shell, clipboard, layout, mouse, renderer::Headless, widget::Tree},
            futures::FutureExt,
        };
        let mut app = App::with_profile(
            crate::runtime::worker::Engine::Demo(crate::runtime::worker::Demo::Complete),
            None,
        );
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        for language in [Language::Spanish, Language::English] {
            app.language = language;
            for size in [Size::new(330.0, 220.0), Size::new(555.0, 360.0)] {
                let mut element = download_view(&app, language.catalog(), app.appearance.palette());
                let mut tree = Tree::new(element.as_widget());
                let widget = element.as_widget_mut();
                let geometry =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let layout = Layout::new(&geometry);
                let panel = layout.children().next().unwrap();
                let column = panel.children().next().unwrap();
                let mut sections = column.children();
                // The toolbar and divider are siblings of the body and footer.
                let toolbar = sections.next().unwrap();
                let _divider = sections.next().unwrap();
                let body = sections.next().unwrap();
                let footer = sections.next().unwrap();
                let title_row = toolbar.children().next().unwrap();
                let add = title_row.children().nth(2).unwrap().bounds();
                let actions = toolbar.children().nth(1).unwrap();
                assert_eq!(actions.children().count(), 4);
                assert!(actions.bounds().height <= 24.01, "{:?}", actions.bounds());
                for action in actions.children() {
                    assert!(action.bounds().width >= 48.0, "{:?}", action.bounds());
                    assert_eq!(action.bounds().y, actions.bounds().y);
                }
                let filters = body.children().next().unwrap();
                let main = body.children().nth(1).unwrap();
                let history = main.children().last().expect("history pane");
                let history_content = history.children().next().expect("history content");
                let list = history_content
                    .children()
                    .last()
                    .expect("history viewport")
                    .bounds();
                let settings = footer.children().nth(1).unwrap().bounds();
                let viewport = Rectangle::with_size(size);
                assert!(list.height >= 35.0, "history viewport {list:?} in {size:?}");
                assert!(list.width >= 290.0, "{list:?}");
                for bounds in [add, settings, filters.bounds(), list] {
                    // Layout is in f32 logical pixels: allow rounding when
                    // comparing the reconstructed far edges.
                    assert!(
                        bounds.x >= viewport.x - 0.01
                            && bounds.y >= viewport.y - 0.01
                            && bounds.x + bounds.width <= viewport.x + viewport.width + 0.01
                            && bounds.y + bounds.height <= viewport.y + viewport.height + 0.01,
                        "{bounds:?} in {size:?}"
                    );
                }
                assert_eq!(filters.children().count(), 4);
                for (target, expected) in [(add, "add"), (settings, "settings")] {
                    let point = Point::new(
                        target.x + target.width / 2.0,
                        target.y + target.height / 2.0,
                    );
                    let mut messages = Vec::new();
                    for event in [
                        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    ] {
                        widget.update(
                            &mut tree,
                            &event,
                            Layout::new(&geometry),
                            mouse::Cursor::Available(point),
                            &renderer,
                            &mut clipboard::Null,
                            &mut Shell::new(&mut messages),
                            &viewport,
                        );
                    }
                    assert!(
                        messages.into_iter().any(|message| matches!(
                            (message, expected),
                            (Message::ShowAdd, "add") | (Message::Preferences, "settings")
                        )),
                        "{expected} not reachable at {size:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn completed_history_row_opens_and_reopens_final_progress_on_one_click() {
        use crate::runtime::worker::{Demo, Engine};
        use crate::ui::dialogs::progress::Mode;
        use radiance_core::download::State;

        let mut app = App::with_profile(Engine::Demo(Demo::Complete), None);
        let id = DownloadId(504);
        app.entries.push(Entry {
            transfer: Download::restore_history(id, 10, Some(10), None, State::Completed).unwrap(),
            name: "finished.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: None,
            retained: None,
            telemetry: crate::ui::telemetry::Telemetry::default(),
            category_override: None,
        });
        let _ = app.update(Message::Select(id));
        let entry = app
            .progress_entry()
            .expect("final progress opens from the row");
        let snapshot = progress_snapshot(&app, entry);
        assert_eq!(snapshot.mode, Mode::Completed);
        assert_eq!((snapshot.received, snapshot.total), (10, Some(10)));
        assert_eq!(snapshot.remaining, None);
        let _ = app.update(Message::CloseAdd);
        assert!(app.progress_entry().is_none());
        assert_eq!(app.selected, Some(id));
        let _ = app.update(Message::Select(id));
        assert_eq!(app.progress_entry().unwrap().transfer.id(), id);
    }

    #[test]
    fn the_total_includes_live_ranges_but_pausing_uses_the_contiguous_prefix() {
        let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
        let id = DownloadId(52);
        let mut transfer = Download::new(id);
        let now = SystemTime::UNIX_EPOCH;
        transfer.command(Command::Start, now).unwrap();
        let attempt = transfer.active_attempt().unwrap();
        transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 12,
                    total: Some(40),
                },
                now,
            )
            .unwrap();
        app.entries.push(Entry {
            transfer,
            name: "fixture.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: None,
            retained: None,
            telemetry: crate::ui::telemetry::Telemetry::restored(Some(12), None),
            category_override: None,
        });
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            crate::runtime::worker::Notice::Connections(4),
        ));
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            crate::runtime::worker::Notice::ConnectionProgress(
                radiance_desktop::ConnectionProgress {
                    index: 3,
                    start: 24,
                    end: 30,
                    received: 6,
                    phase: radiance_desktop::ConnectionPhase::Buffered,
                },
            ),
        ));
        let end = std::time::Instant::now();
        let _ = app.update(Message::TransferBatch(
            id,
            attempt,
            vec![
                crate::runtime::worker::Notice::NetworkProgress {
                    received: 14,
                    sampled_at: end - std::time::Duration::from_millis(500),
                },
                crate::runtime::worker::Notice::NetworkProgress {
                    received: 18,
                    sampled_at: end,
                },
            ],
        ));
        let collapsed = progress_snapshot(&app, &app.entries[0]);
        assert!(collapsed.lanes.is_none());
        assert_eq!(collapsed.speed, Some(8));

        app.show_progress_details = true;
        let live = progress_snapshot(&app, &app.entries[0]);
        assert_eq!(live.received, 18);
        assert_eq!(live.checkpoint, Some(12));
        assert_eq!(live.connections, 4);
        let lanes = live.lanes.unwrap();
        assert!(lanes[0].is_none() && lanes[1].is_none() && lanes[3].is_none());
        assert_eq!(lanes[2].unwrap().progress.received, 6);
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            crate::runtime::worker::Notice::Connections(2),
        ));
        assert_eq!(progress_snapshot(&app, &app.entries[0]).connections, 2);
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            crate::runtime::worker::Notice::Connections(1),
        ));
        assert!(progress_snapshot(&app, &app.entries[0]).lanes.is_none());
        let _ = app.update(Message::Transfer(
            id,
            attempt,
            crate::runtime::worker::Notice::Paused,
        ));
        let stopped = progress_snapshot(&app, &app.entries[0]);
        assert_eq!(stopped.received, 12);
        assert_eq!(stopped.checkpoint, Some(12));
        assert_eq!(stopped.speed, None);
    }

    #[test]
    fn live_history_shares_the_modal_estimate_and_keeps_the_date_on_one_line() {
        use std::time::{Duration, Instant};
        let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
        app.language = Language::Spanish;
        let id = DownloadId(51);
        let mut transfer = Download::new(id);
        transfer
            .command(Command::Start, SystemTime::UNIX_EPOCH)
            .unwrap();
        let attempt = transfer.active_attempt().unwrap();
        transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 100,
                    total: Some(13_000),
                },
                SystemTime::UNIX_EPOCH,
            )
            .unwrap();
        let start = Instant::now();
        let mut telemetry = crate::ui::telemetry::Telemetry::default();
        telemetry.sample(start - Duration::from_secs(1), 0);
        telemetry.sample(start, 100);
        app.entries.push(Entry {
            transfer,
            name: "fixture.zip".into(),
            category: Category::Archive,
            description: String::new(),
            path: None,
            retained: None,
            telemetry,
            category_override: None,
        });
        let entry = &app.entries[0];
        let remaining = transfer_estimates(&app, entry, start).1;
        assert_eq!(remaining, Some(Duration::from_secs(129)));
        let formatted = history_cells(entry, app.language, app.preferences.units, remaining);
        assert_eq!(formatted[4], "2 min 9 s");
        assert_eq!(formatted[5], "01/01/70 00:00");
        assert_eq!(progress_snapshot(&app, entry).remaining, remaining);
        let stale = transfer_estimates(&app, entry, start + Duration::from_secs(3)).1;
        assert_eq!(
            history_cells(entry, app.language, app.preferences.units, stale)[4],
            "—"
        );
    }

    #[test]
    fn history_hover_only_changes_text_until_a_row_is_selected() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let palette = *appearance.colors();
            let idle = history_row_style(palette, button::Status::Active, false);
            let hovered = history_row_style(palette, button::Status::Hovered, false);
            assert_eq!(idle.background, None);
            assert_eq!(hovered.background, None);
            assert_ne!(hovered.text_color, idle.text_color);
            let selected = history_row_style(palette, button::Status::Active, true);
            assert_eq!(selected.background, None);
            assert_eq!(selected.border.width, 0.0);
            assert_eq!(selected.text_color, color(palette.action));
            assert_ne!(selected.text_color, idle.text_color);
            assert_eq!(selected.border.radius, 0.0.into());
            assert!(selected.snap);
        }
    }

    #[test]
    fn only_selected_controls_have_a_colored_background() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = *appearance.colors();
            let idle = control_style(colors, button::Status::Active, false);
            assert_eq!(idle.text_color, color(colors.action));
            assert_eq!(idle.background, None);
            let selected_idle = control_style(colors, button::Status::Active, true);
            assert!(selected_idle.snap);
            assert_eq!(
                selected_idle.background,
                Some(color(colors.selected).into())
            );
            for state in [button::Status::Hovered, button::Status::Pressed] {
                let unselected = control_style(colors, state, false);
                assert_eq!(unselected.text_color, color(colors.action_hover));
                assert_eq!(unselected.background, None);
                let selected = control_style(colors, state, true);
                assert_eq!(selected.text_color, color(colors.on_selected));
                assert!(selected.snap);
                assert_eq!(
                    selected.background,
                    Some(color(colors.selected_hover).into())
                );
                assert_ne!(selected.background, selected_idle.background);
            }
            let disabled = control_style(colors, button::Status::Disabled, false);
            assert_eq!(disabled.text_color, color(colors.muted));
            assert_eq!(disabled.background, None);
        }
    }

    #[test]
    fn switching_language_localizes_history_without_changing_user_text() {
        let mut app = App::with_profile(crate::runtime::worker::Engine::Real, None);
        app.language = Language::English;
        let mut transfer = Download::new(DownloadId(5));
        let time = SystemTime::UNIX_EPOCH;
        transfer.command(Command::Start, time).unwrap();
        let attempt = transfer.active_attempt().unwrap();
        transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 0,
                    total: Some(1536),
                },
                time,
            )
            .unwrap();
        app.entries.push(Entry {
            transfer,
            name: "café Original.pdf".into(),
            category: Category::Document,
            description: "Don't translate: revisión ñ".into(),
            path: None,
            retained: None,
            telemetry: crate::ui::telemetry::Telemetry::default(),
            category_override: None,
        });

        let english = cells(&app.entries[0], app.language, app.preferences.units);
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsLanguage(Some(Language::Spanish)));
        let spanish = cells(&app.entries[0], app.language, app.preferences.units);
        assert_eq!(english[0], spanish[0]);
        assert_eq!(english[6], spanish[6]);
        assert_eq!(
            english[1..],
            [
                "Documents",
                "1.5 KiB",
                "Downloading",
                "—",
                "1970-01-01 00:00 UTC",
                "Don't translate: revisión ñ"
            ]
        );
        assert_eq!(
            spanish[1..],
            [
                "Documentos",
                "1,5 KiB",
                "Descargando",
                "—",
                "01/01/1970 00:00 UTC",
                "Don't translate: revisión ñ"
            ]
        );
        let _ = app.update(Message::SettingsLanguage(Some(Language::English)));
        assert_eq!(
            cells(&app.entries[0], app.language, app.preferences.units),
            english
        );
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsUnits(ByteUnits::Si));
        let decimal = cells(&app.entries[0], app.language, app.preferences.units);
        assert_eq!(decimal[2], "1.5 kB");
        assert_eq!(
            progress_snapshot(&app, &app.entries[0]).units,
            ByteUnits::Si
        );
        assert_eq!(decimal[0], english[0]);
    }
}
