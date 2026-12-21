use std::{sync::LazyLock, time::Instant};

use super::{checkbox, dialog_button, flat_input};
use crate::{
    app::{Message, schedule_time::ClockFormat},
    color,
    graphics::{Backend, TextSize},
    profile::formats::Category,
    profile::formats::built_in_extensions,
    profile::preferences::{
        MAX_ACTIVE_DOWNLOADS, MAX_QUOTA_HOURS, MAX_QUOTA_MB, MAX_SPEED_LIMIT_KBPS, Preferences,
    },
    runtime::notifications::NotificationKind,
    ui::components::hatched_rule,
    ui::views::{HEADING, control_style, flat_panel, flat_scrollbar},
};
use iced::{
    Alignment, Border, Color, Element, Event, Length, Pixels, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, operation::Focusable, tree},
    },
    keyboard,
    widget::{Button, button, column, container, responsive, row, rule, scrollable, text},
};
use radiance_desktop::{
    ConnectionLimit,
    i18n::{ByteUnits, Catalog, Language},
    theme::{Appearance, Colors},
};

#[derive(Clone, Copy)]
pub enum Concurrency {
    Global,
    Host,
    Queue,
}

#[derive(Clone)]
pub struct Editor {
    pub values: Preferences,
    pub graphics: Backend,
    pub graphics_notice: Option<Instant>,
    pub notification_test_failed: bool,
    pub active: Category,
    pub page: Page,
    pub write_error: bool,
    categories_valid: bool,
    user_agent_valid: bool,
    connection_draft: [String; 3],
}

impl Editor {
    pub(crate) fn new(values: Preferences, graphics: Backend, active: Category) -> Self {
        let categories_valid = values.valid_categories();
        let user_agent_valid = values.valid_user_agent();
        let connection_draft = [
            values.speed_limit_kbps.to_string(),
            values.quota_mb.to_string(),
            values.quota_hours.to_string(),
        ];
        Self {
            values,
            graphics,
            graphics_notice: None,
            notification_test_failed: false,
            active,
            page: Page::General,
            write_error: false,
            categories_valid,
            user_agent_valid,
            connection_draft,
        }
    }

    pub(crate) fn edit_connection_number(
        &mut self,
        field: ConnectionField,
        draft: String,
    ) -> Option<u32> {
        let value = field.parse(&draft);
        self.connection_draft[field as usize] = draft;
        value
    }

    pub(crate) fn refresh_validation(&mut self) {
        self.categories_valid = self.values.valid_categories();
        self.user_agent_valid = self.values.valid_user_agent();
    }
}

#[derive(Clone, Copy)]
pub enum ConnectionField {
    Speed,
    QuotaAmount,
    QuotaHours,
}

impl ConnectionField {
    fn parse(self, draft: &str) -> Option<u32> {
        let max = match self {
            Self::Speed => MAX_SPEED_LIMIT_KBPS,
            Self::QuotaAmount => MAX_QUOTA_MB,
            Self::QuotaHours => u32::from(MAX_QUOTA_HOURS),
        };
        if !draft.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        draft.parse().ok().filter(|value| (1..=max).contains(value))
    }

    pub(crate) fn apply(self, preferences: &mut Preferences, value: u32) {
        match self {
            Self::Speed => preferences.speed_limit_kbps = value,
            Self::QuotaAmount => preferences.quota_mb = value,
            Self::QuotaHours => {
                if let Ok(hours) = u16::try_from(value) {
                    preferences.quota_hours = hours;
                }
            }
        }
    }
}

static BUILT_IN_LABELS: LazyLock<[String; Category::ALL.len()]> =
    LazyLock::new(|| Category::ALL.map(|category| built_in_extensions(category).join(", ")));

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    #[default]
    General,
    Downloads,
    Connection,
    Credentials,
    Notifications,
    Theme,
    Graphics,
    Categories,
}

impl Page {
    const ALL: [Self; 8] = [
        Self::General,
        Self::Downloads,
        Self::Connection,
        Self::Credentials,
        Self::Notifications,
        Self::Theme,
        Self::Graphics,
        Self::Categories,
    ];

    fn label(self, catalog: &'static Catalog) -> &'static str {
        match self {
            Self::General => catalog.settings_general,
            Self::Downloads => catalog.settings_downloads,
            Self::Connection => catalog.settings_connection,
            Self::Credentials if std::ptr::eq(catalog, Language::Spanish.catalog()) => {
                "Credenciales"
            }
            Self::Credentials => "Credentials",
            Self::Notifications => catalog.settings_notifications,
            Self::Theme => catalog.theme,
            Self::Graphics => catalog.settings_graphics,
            Self::Categories => catalog.category_settings,
        }
    }
}

pub(crate) fn view<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
) -> Element<'a, Message> {
    responsive(move |size| {
        if size.width < 620.0 || size.height < 400.0 {
            compact(editor, catalog, colors, site_rules)
        } else {
            wide(editor, catalog, colors, site_rules)
        }
    })
    .into()
}

fn wide<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
) -> Element<'a, Message> {
    let mut navigation = column![hatched_rule(colors)].spacing(2);
    for page in Page::ALL {
        navigation = navigation.push(focusable_button(
            navigation_button(page, editor.page == page, catalog, colors),
            Some(Message::SettingsPage(page)),
            colors,
        ));
    }
    let options = options_panel(editor, catalog, colors, false, site_rules);
    let body = row![
        scrollable(navigation)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
        scrollable(options)
            .id(OPTIONS_SCROLL)
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
    ]
    .spacing(22)
    .height(Length::Fill);
    let panel = container(
        column![
            text(catalog.settings)
                .font(HEADING)
                .size(38)
                .line_height(Pixels(47.0)),
            hatched_rule(colors),
            body,
        ]
        .spacing(13),
    )
    .padding([18, 24])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(flat_panel(colors));
    let panel = row![
        rule::vertical(4).style(move |theme| rule::Style {
            color: color(colors.bar),
            snap: true,
            ..rule::default(theme)
        }),
        panel,
    ]
    .height(Length::Fill);
    let back = back_button(catalog, colors, false);
    container(column![panel, back].spacing(10))
        .padding([20, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style::default().background(color(colors.background)))
        .into()
}

fn compact<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
) -> Element<'a, Message> {
    let current = Page::ALL
        .iter()
        .position(|&page| page == editor.page)
        .unwrap_or_default();
    let direction = |label, delta| {
        let index = (current + delta) % Page::ALL.len();
        step_button(label, Some(Message::SettingsPage(Page::ALL[index])), colors)
    };
    let navigation = row![
        back_button(catalog, colors, true),
        direction("‹", Page::ALL.len() - 1),
        text(editor.page.label(catalog))
            .size(16)
            .line_height(Pixels(19.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        direction("›", 1),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let mut content = column![navigation].spacing(6);
    if editor.page == Page::Graphics {
        // Keep the control needed to undo a large scale outside the scroll pane.
        content = content.push(text_size_controls(editor, catalog, colors, true));
    }
    content = content.push(
        scrollable(options_panel(editor, catalog, colors, true, site_rules))
            .id(OPTIONS_SCROLL)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(flat_scrollbar(colors)),
    );
    container(content)
        .padding(8)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(flat_panel(colors))
        .into()
}

fn options_panel<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
    site_rules: (&'a [crate::profile::site_rules::SiteRule], bool),
) -> iced::widget::Column<'a, Message> {
    let selected = match editor.page {
        Page::General => general(editor, catalog, colors),
        Page::Downloads => downloads(editor, catalog, colors),
        Page::Connection => connection(editor, catalog, colors),
        Page::Credentials => {
            super::credentials::settings(site_rules.0, site_rules.1, catalog, colors)
        }
        Page::Notifications => notifications(editor, catalog, colors),
        Page::Theme => theme(editor, catalog, colors),
        Page::Graphics => graphics(editor, catalog, colors, compact),
        Page::Categories => categories(editor, catalog, colors),
    };
    let mut options = column![hatched_rule(colors), selected]
        .width(Length::Fill)
        .spacing(10)
        .padding([0, 4]);
    let hint = if editor.write_error {
        Some(catalog.settings_write_error)
    } else if !editor.categories_valid {
        Some(catalog.invalid_category)
    } else {
        None
    };
    if let Some(hint) = hint {
        options = options.push(text(hint).size(14).color(color(colors.error)));
    }
    options
}

fn back_button(
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    focusable_button(
        button(
            text(catalog.settings_back)
                .font(HEADING)
                .size(if compact { 16 } else { 32 })
                .line_height(Pixels(if compact { 22.0 } else { 39.0 }))
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([3, 10])
        .style(move |_, state| control_style(colors, state, false))
        .on_press(Message::CloseAdd),
        Some(Message::CloseAdd),
        colors,
    )
}

fn step_button(
    label: &'static str,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    focusable_button(
        button(text(label).size(19))
            .padding([2, 9])
            .height(29)
            .style(move |_, state| control_style(colors, state, false))
            .on_press_maybe(action.clone()),
        action,
        colors,
    )
}

pub(super) fn focusable_button(
    child: Button<'static, Message>,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    Element::new(FocusButton {
        child: child.into(),
        action,
        outline: color(colors.bar),
    })
}

struct FocusButton {
    child: Element<'static, Message>,
    action: Option<Message>,
    outline: Color,
}

#[derive(Default)]
struct FocusState(bool);

impl Focusable for FocusState {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}

impl Widget<Message, Theme, Renderer> for FocusButton {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<FocusState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(FocusState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
        if self.action.is_none() {
            tree.state.downcast_mut::<FocusState>().unfocus();
        }
    }
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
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
        if self.action.is_some() {
            operation.focusable(
                None,
                layout.bounds(),
                tree.state.downcast_mut::<FocusState>(),
            );
        }
        self.child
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
        if !shell.is_event_captured()
            && tree.state.downcast_ref::<FocusState>().is_focused()
            && viewport.intersects(&layout.bounds())
            && let Some(action) = &self.action
            && matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Enter | keyboard::key::Named::Space),
                    repeat: false, modifiers, ..
                }) if modifiers.is_empty()
            )
        {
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
        if tree.state.downcast_ref::<FocusState>().is_focused() {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: Border {
                        color: self.outline,
                        width: 1.0,
                        ..Border::default()
                    },
                    snap: true,
                    ..renderer::Quad::default()
                },
                Color::TRANSPARENT,
            );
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
}

fn navigation_button(
    page: Page,
    selected: bool,
    catalog: &'static Catalog,
    colors: Colors,
) -> Button<'static, Message> {
    button(
        text(page.label(catalog))
            .size(20)
            .line_height(Pixels(25.0))
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding([2, 15])
    .style(move |_, state| control_style(colors, state, selected))
    .on_press(Message::SettingsPage(page))
}

pub const OPTIONS_SCROLL: &str = "radiance.settings.options";

fn general<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let language = editor.values.language;
    let options = column![
        choice(
            catalog.system_language,
            language.is_none(),
            Message::SettingsLanguage(None),
            colors,
        ),
        choice(
            "English",
            language == Some(Language::English),
            Message::SettingsLanguage(Some(Language::English)),
            colors,
        ),
        choice(
            "Español",
            language == Some(Language::Spanish),
            Message::SettingsLanguage(Some(Language::Spanish)),
            colors,
        ),
    ]
    .spacing(3);
    let spanish = std::ptr::eq(catalog, Language::Spanish.catalog());
    let title = |en, es| if spanish { es } else { en };
    let layout = editor.values.history_layout;
    let columns = catalog
        .columns
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, label)| {
            checkbox(
                label,
                layout.column(index),
                Message::SettingsHistoryColumn(index, !layout.column(index)),
                colors,
            )
            .into()
        });
    let actions = crate::ui::views::toolbar_labels(catalog)
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            checkbox(
                label,
                layout.action(index),
                Message::SettingsToolbarAction(index, !layout.action(index)),
                colors,
            )
            .into()
        });
    column![
        heading(catalog.language),
        container(options).max_width(295),
        hatched_rule(colors),
        heading(title("Clock format", "Formato del reloj")),
        row(ClockFormat::ALL.into_iter().map(|format| {
            let label = match format {
                ClockFormat::System => title("System", "Del sistema"),
                ClockFormat::H12 => title("12 hours", "12 horas"),
                ClockFormat::H24 => title("24 hours", "24 horas"),
            };
            item(
                label,
                editor.values.clock_format == format,
                Message::SettingsClockFormat(format),
                colors,
            )
            .into()
        }))
        .spacing(5)
        .wrap(),
        text(title(
            "Used for scheduled downloads. Does not change the scheduled time.",
            "Se usa en descargas programadas. No cambia la hora ya programada.",
        ))
        .size(13)
        .color(color(colors.muted)),
        hatched_rule(colors),
        heading(catalog.tray_settings),
        checkbox(
            catalog.tray_minimize_enabled,
            editor.values.minimize_to_tray,
            Message::SettingsMinimizeToTray(!editor.values.minimize_to_tray),
            colors,
        ),
        text(catalog.tray_fallback)
            .size(13)
            .color(color(colors.muted)),
    ]
    .push(hatched_rule(colors))
    .push(heading(title("History columns", "Columnas del historial")))
    .extend(columns)
    .push(hatched_rule(colors))
    .push(heading(title("Toolbar buttons", "Botones de la barra")))
    .extend(actions)
    .spacing(5)
    .into()
}

fn theme<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let theme = editor.values.theme;
    column![
        heading(catalog.theme),
        checkbox(
            catalog.use_light,
            theme == Appearance::Light,
            Message::SettingsAppearance(Appearance::Light),
            colors,
        ),
        checkbox(
            catalog.use_dark,
            theme == Appearance::Dark,
            Message::SettingsAppearance(Appearance::Dark),
            colors,
        ),
    ]
    .spacing(5)
    .into()
}

fn graphics<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let mut options = column![].spacing(3);
    for backend in Backend::ALL {
        options = options.push(choice(
            backend.label(catalog),
            editor.values.graphics == backend,
            Message::SettingsGraphics(backend),
            colors,
        ));
    }
    let mut form = column![].spacing(9);
    if !compact {
        form = form
            .push(text_size_controls(editor, catalog, colors, false))
            .push(hatched_rule(colors));
    }
    form = form
        .push(heading(catalog.settings_graphics))
        .push(container(options).max_width(295))
        .push(
            text(format!(
                "{}: {}",
                catalog.graphics_in_use,
                editor.graphics.label(catalog)
            ))
            .size(14)
            .wrapping(text::Wrapping::WordOrGlyph),
        )
        .push(
            text(catalog.graphics_fallback_hint)
                .size(14)
                .wrapping(text::Wrapping::WordOrGlyph)
                .color(color(colors.muted)),
        );
    if editor.graphics_notice.is_some() {
        form = form.push(
            text(catalog.graphics_restart_hint)
                .size(14)
                .color(color(colors.warning)),
        );
    }
    form.into()
}

fn text_size_controls(
    editor: &Editor,
    catalog: &'static Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let selected = editor.values.text_size;
    let choices: Element<'static, Message> = if compact {
        let index = TextSize::ALL
            .iter()
            .position(|&size| size == selected)
            .unwrap_or_default();
        let previous = index
            .checked_sub(1)
            .map(|index| Message::SettingsTextSize(TextSize::ALL[index]));
        let next = TextSize::ALL
            .get(index + 1)
            .copied()
            .map(Message::SettingsTextSize);
        row![
            step_button("−", previous, colors),
            text(selected.label(catalog))
                .size(15)
                .line_height(Pixels(18.0))
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .align_x(Alignment::Center),
            step_button("+", next, colors),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        let mut choices = row![].spacing(3);
        for size in TextSize::ALL {
            let action = Message::SettingsTextSize(size);
            choices = choices.push(focusable_button(
                button(
                    text(size.label(catalog))
                        .size(15)
                        .line_height(Pixels(20.0))
                        .wrapping(text::Wrapping::WordOrGlyph),
                )
                .padding([4, 8])
                .style(move |_, state| control_style(colors, state, size == selected))
                .on_press(action.clone()),
                Some(action),
                colors,
            ));
        }
        choices.wrap().into()
    };
    column![
        heading(catalog.text_size)
            .size(if compact { 19 } else { 24 })
            .line_height(Pixels(if compact { 23.0 } else { 31.0 })),
        text(catalog.text_size_hint)
            .size(13)
            .line_height(Pixels(16.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .color(color(colors.muted)),
        choices,
    ]
    .spacing(4)
    .into()
}

fn connection<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let info = |label: &'static str| text(label).size(13).color(color(colors.muted));
    let invalid = |label: &'static str| text(label).size(13).color(color(colors.error));
    let number = |field: ConnectionField, label: &'static str| {
        column![
            text(label).size(14),
            flat_input("", &editor.connection_draft[field as usize], colors)
                .width(150)
                .on_input(move |value| Message::SettingsConnectionNumber(field, value)),
        ]
        .spacing(3)
        .width(150)
    };
    let valid = |field: ConnectionField| {
        field
            .parse(&editor.connection_draft[field as usize])
            .is_some()
    };
    let mut limits = row![].spacing(5);
    for limit in ConnectionLimit::OPTIONS {
        limits = limits.push(
            item(
                limit.get().to_string(),
                editor.values.max_connections == limit,
                Message::SettingsConnections(limit),
                colors,
            )
            .width(42),
        );
    }
    let mut speed = column![
        heading(catalog.connection_speed),
        checkbox(
            catalog.connection_speed_enabled,
            editor.values.speed_limit_enabled,
            Message::SettingsSpeedLimitEnabled(!editor.values.speed_limit_enabled),
            colors,
        ),
        number(ConnectionField::Speed, catalog.connection_speed_value),
        info(catalog.connection_speed_hint),
    ]
    .spacing(6);
    if !valid(ConnectionField::Speed) {
        speed = speed.push(invalid(catalog.connection_speed_invalid));
    }

    let mut quota = column![
        heading(catalog.connection_quota),
        checkbox(
            catalog.connection_quota_enabled,
            editor.values.quota_enabled,
            Message::SettingsQuotaEnabled(!editor.values.quota_enabled),
            colors,
        ),
        row![
            number(ConnectionField::QuotaAmount, catalog.connection_quota_value),
            number(ConnectionField::QuotaHours, catalog.connection_quota_period),
        ]
        .spacing(10)
        .wrap(),
        checkbox(
            catalog.connection_quota_warn,
            editor.values.quota_warn,
            Message::SettingsQuotaWarning(!editor.values.quota_warn),
            colors,
        ),
        info(catalog.connection_quota_hint),
    ]
    .spacing(6);
    if !valid(ConnectionField::QuotaAmount) || !valid(ConnectionField::QuotaHours) {
        quota = quota.push(invalid(catalog.connection_quota_invalid));
    }

    let spanish = std::ptr::eq(catalog, Language::Spanish.catalog());
    let caption = |en, es| if spanish { es } else { en };
    let concurrency = |label: &'static str, limit, value: u8| {
        let update = |value| Message::SettingsConcurrency(limit, value);
        column![
            text(label).size(14),
            row![
                step_button("−", (value > 1).then(|| update(value - 1)), colors),
                text(value.to_string())
                    .size(15)
                    .width(26)
                    .align_x(Alignment::Center),
                step_button(
                    "+",
                    (value < MAX_ACTIVE_DOWNLOADS).then(|| update(value + 1)),
                    colors
                ),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        ]
        .spacing(3)
    };
    column![
        heading(caption("Files at a time", "Archivos a la vez")),
        info(caption(
            "The queue cannot exceed the total or per-server limit. The server is taken from the original link.",
            "La cola no puede superar el límite total ni el del mismo servidor, que se determina por el enlace original.",
        )),
        row![
            concurrency(caption("Total", "En total"), Concurrency::Global, editor.values.max_active_downloads),
            concurrency(caption("Same server", "Mismo servidor"), Concurrency::Host, editor.values.max_active_per_host),
            concurrency(caption("From queue", "Desde la cola"), Concurrency::Queue, editor.values.max_active_queued),
        ].spacing(18).wrap(),
        hatched_rule(colors),
        heading(caption("Connections per file", "Conexiones por archivo")),
        info(caption(
            "A single file can use several connections. Changes apply to new transfers.",
            "Un mismo archivo puede usar varias conexiones. Los cambios se aplican a las transferencias nuevas.",
        )),
        limits.wrap(),
        hatched_rule(colors),
        speed,
        hatched_rule(colors),
        quota,
    ]
    .spacing(8)
    .into()
}

fn notifications(
    editor: &Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let mut form = column![
        heading(catalog.settings_notifications),
        text(catalog.settings_notifications_hint)
            .size(14)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    for kind in NotificationKind::ALL {
        let name = match kind {
            NotificationKind::Completed => catalog.notification_completed_setting,
            NotificationKind::NetworkFailed => catalog.notification_network_failed_setting,
            NotificationKind::Restarted => catalog.notification_restarted_setting,
            NotificationKind::ActionRequired => catalog.notification_action_required_setting,
            NotificationKind::Started => catalog.notification_started_setting,
        };
        let enabled = if kind == NotificationKind::Started {
            editor.values.notification_started
        } else {
            editor.values.notifications[kind.index()]
        };
        form = form.push(checkbox(
            name,
            enabled,
            Message::SettingsNotification(kind, !enabled),
            colors,
        ));
    }
    form = form.push(hatched_rule(colors)).push(
        button(text(catalog.notification_test).size(15))
            .padding([6, 10])
            .style(move |_, state| control_style(colors, state, false))
            .on_press(Message::TestNotification),
    );
    if editor.notification_test_failed {
        form = form.push(
            text(catalog.notification_test_failed)
                .size(14)
                .color(color(colors.error)),
        );
    }
    form.into()
}

fn downloads<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut form = column![
        heading(catalog.units),
        row![
            item(
                catalog.units_iec,
                editor.values.units == ByteUnits::Iec,
                Message::SettingsUnits(ByteUnits::Iec),
                colors,
            ),
            item(
                catalog.units_si,
                editor.values.units == ByteUnits::Si,
                Message::SettingsUnits(ByteUnits::Si),
                colors,
            ),
        ]
        .spacing(5)
        .wrap(),
        hatched_rule(colors),
        checkbox(
            catalog.remember_folder,
            editor.values.remember,
            Message::RememberFolder,
            colors
        ),
        hatched_rule(colors),
        checkbox(
            catalog.clipboard_autofill,
            editor.values.clipboard_autofill,
            Message::SettingsClipboardAutofill(!editor.values.clipboard_autofill),
            colors
        ),
        hatched_rule(colors),
        heading(catalog.download_user_agent),
        flat_input(
            radiance_http::DEFAULT_USER_AGENT,
            &editor.values.user_agent,
            colors
        )
        .width(Length::Fill)
        .on_input(Message::SettingsUserAgent),
        text(catalog.download_user_agent_hint)
            .size(13)
            .color(color(colors.muted)),
    ]
    .spacing(8);
    if !editor.user_agent_valid {
        form = form.push(
            text(catalog.download_user_agent_invalid)
                .size(14)
                .color(color(colors.error)),
        );
    }
    form = form.push(hatched_rule(colors)).push(checkbox(
        catalog.preserve_remote_modified,
        editor.values.preserve_remote_modified,
        Message::SettingsPreserveRemoteModified(!editor.values.preserve_remote_modified),
        colors,
    ));
    let directory = editor.values.partial_directory.as_deref();
    form = form
        .push(hatched_rule(colors))
        .push(heading(catalog.partial_directory))
        .push(super::marquee::ellipsized_label(
            directory.map_or_else(
                || catalog.partial_directory_default.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            ),
            14.0,
            22.0,
            None,
        ))
        .push(
            row![
                dialog_button(catalog.browse_folder, colors)
                    .on_press(Message::BrowsePartialDirectory),
                dialog_button(catalog.partial_directory_reset, colors)
                    .on_press_maybe(directory.map(|_| Message::SettingsResetPartialDirectory)),
            ]
            .spacing(8)
            .wrap(),
        )
        .push(
            text(catalog.partial_directory_hint)
                .size(13)
                .color(color(colors.muted)),
        );
    form.into()
}

fn categories<'a>(
    editor: &'a Editor,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'a, Message> {
    let mut categories = row![].spacing(3);
    for category in Category::ALL {
        categories = categories.push(item(
            catalog.categories[category.index() + 1],
            category == editor.active,
            Message::EditCategory(category),
            colors,
        ));
    }
    let rule = editor.values.rule(editor.active);
    column![
        heading(catalog.category_settings),
        categories.wrap(),
        hatched_rule(colors),
        label(catalog.category_name),
        flat_input(catalog.category_name, &rule.name, colors).on_input(Message::CategoryName),
        label(catalog.built_in_extensions),
        text(BUILT_IN_LABELS[editor.active.index()].as_str())
            .size(13)
            .line_height(Pixels(19.0))
            .color(color(colors.muted)),
        label(catalog.category_extensions),
        flat_input(catalog.extensions_hint, &rule.extensions, colors)
            .on_input(Message::CategoryExtensions),
        label(catalog.category_folder),
        row![
            flat_input(catalog.category_folder, &rule.folder, colors)
                .on_input(Message::CategoryFolder),
            dialog_button(catalog.browse_folder, colors).on_press(Message::BrowseCategory),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        checkbox(
            catalog.category_default,
            editor.values.default == editor.active,
            Message::CategoryDefault,
            colors
        ),
    ]
    .spacing(7)
    .into()
}

fn heading(value: &'static str) -> iced::widget::Text<'static> {
    text(value).font(HEADING).size(24).line_height(Pixels(31.0))
}

fn label(value: &'static str) -> iced::widget::Text<'static> {
    text(value).size(14).line_height(Pixels(20.0))
}

fn choice(
    label: &'static str,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(label).size(21).line_height(Pixels(26.0))).center_y(35))
        .width(Length::Fill)
        .padding([0, 15])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

fn item(
    value: impl Into<String>,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(value.into()).size(13).line_height(Pixels(18.0))).center_y(27))
        .padding([0, 9])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::FutureExt;
    use iced::{
        Color, Event, Font, Rectangle, Renderer, Size, Theme,
        advanced::{
            Layout, Shell, clipboard, layout, mouse,
            renderer::{Headless, Style},
            widget::Tree,
        },
    };

    #[test]
    fn compact_graphics_keeps_back_and_scale_accessible_at_two_hundred_percent() {
        #[derive(Default)]
        struct FocusSmaller {
            buttons: Vec<Rectangle>,
            options: Option<Rectangle>,
        }

        impl Operation for FocusSmaller {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }

            fn focusable(
                &mut self,
                _id: Option<&iced::advanced::widget::Id>,
                bounds: Rectangle,
                state: &mut dyn Focusable,
            ) {
                // Back, previous section, next section, then the enabled "−".
                if self.buttons.len() == 3 {
                    state.focus();
                }
                self.buttons.push(bounds);
            }

            fn scrollable(
                &mut self,
                _id: Option<&iced::advanced::widget::Id>,
                bounds: Rectangle,
                _content: Rectangle,
                _translation: iced::Vector,
                _state: &mut dyn iced::advanced::widget::operation::Scrollable,
            ) {
                self.options = Some(bounds);
            }
        }

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let enter = keyboard::Key::Named(keyboard::key::Named::Enter);
        let event = Event::Keyboard(keyboard::Event::KeyPressed {
            key: enter.clone(),
            modified_key: enter,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        for size in [Size::new(330.0, 220.0), Size::new(555.0, 360.0)] {
            for language in [Language::Spanish, Language::English] {
                let mut editor = Editor::new(
                    Preferences {
                        text_size: TextSize::P200,
                        ..Preferences::default()
                    },
                    Backend::Vulkan,
                    Category::Document,
                );
                editor.page = Page::Graphics;
                let mut view = view(
                    &editor,
                    language.catalog(),
                    *Appearance::Dark.colors(),
                    (&[], false),
                );
                let mut tree = Tree::new(view.as_widget());
                let widget = view.as_widget_mut();
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                let mut focus = FocusSmaller::default();
                widget.operate(&mut tree, Layout::new(&node), &renderer, &mut focus);
                assert_eq!(node.size(), size);
                assert_eq!(focus.buttons.len(), 4);
                let options = focus.options.expect("backend options remain scrollable");
                assert!(options.height >= 40.0);
                for bounds in focus.buttons {
                    assert!(bounds.width > 0.0 && bounds.height > 0.0);
                    assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= size.width);
                    assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= options.y);
                }
                let mut messages = Vec::new();
                widget.update(
                    &mut tree,
                    &event,
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
                assert!(matches!(
                    messages.as_slice(),
                    [Message::SettingsTextSize(TextSize::P175)]
                ));
            }
        }
    }

    #[test]
    fn connection_drafts_keep_invalid_text_and_apply_independent_valid_values() {
        use crate::{app::App, runtime::worker::Engine};

        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsPage(Page::Connection));
        let _ = app.update(Message::SettingsSpeedLimitEnabled(true));
        assert!(app.preferences.speed_limit_enabled);
        for draft in ["", "0", "1000001", "3.5", " 12", "+12"] {
            let _ = app.update(Message::SettingsConnectionNumber(
                ConnectionField::Speed,
                draft.into(),
            ));
            assert_eq!(app.preferences.speed_limit_kbps, 1_024);
            assert_eq!(
                app.settings.as_ref().unwrap().connection_draft[ConnectionField::Speed as usize],
                draft,
            );
        }
        let _ = app.update(Message::SettingsQuotaEnabled(true));
        let _ = app.update(Message::SettingsConnectionNumber(
            ConnectionField::QuotaAmount,
            "325".into(),
        ));
        let _ = app.update(Message::SettingsConnectionNumber(
            ConnectionField::QuotaHours,
            "8761".into(),
        ));
        let _ = app.update(Message::SettingsQuotaWarning(false));
        assert!(app.preferences.quota_enabled);
        assert_eq!(app.preferences.quota_mb, 325);
        assert_eq!(app.preferences.quota_hours, 5);
        assert!(!app.preferences.quota_warn);
        let _ = app.update(Message::SettingsConnectionNumber(
            ConnectionField::Speed,
            "386".into(),
        ));
        let _ = app.update(Message::SettingsConnectionNumber(
            ConnectionField::QuotaHours,
            "7".into(),
        ));
        assert_eq!(app.preferences.speed_limit_kbps, 386);
        assert_eq!(app.preferences.quota_hours, 7);
    }

    #[test]
    fn notification_navigation_keeps_all_label_lines_inside_the_button() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        for language in [Language::Spanish, Language::English] {
            let height = |width| {
                let mut button: Element<'_, Message> = navigation_button(
                    Page::Notifications,
                    true,
                    language.catalog(),
                    *Appearance::Dark.colors(),
                )
                .into();
                let mut tree = Tree::new(button.as_widget());
                let node = button.as_widget_mut().layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(Size::ZERO, Size::new(width, 250.0)),
                );
                let label = node.children()[0].bounds();
                assert!(label.y + label.height <= node.size().height);
                node.size().height
            };
            assert_eq!(height(230.0), 29.0);
            assert!(height(115.0) > 29.0);
        }
    }

    #[test]
    fn started_notice_is_independent_and_reflected_when_reopening_settings() {
        use crate::{app::App, runtime::worker::Engine};

        let mut app = App::with_profile(Engine::Real, None);
        let initially_enabled = app.preferences.notification_started;
        let original = app.preferences.notifications;
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsPage(Page::Notifications));
        let _ = app.update(Message::SettingsNotification(
            NotificationKind::Started,
            !initially_enabled,
        ));
        assert_eq!(app.preferences.notifications, original);
        assert_eq!(app.preferences.notification_started, !initially_enabled);
        let _ = app.update(Message::CloseAdd);
        let _ = app.update(Message::Preferences);
        let editor = app.settings.as_ref().unwrap();
        assert_eq!(editor.values.notification_started, !initially_enabled);
    }

    #[test]
    fn notification_choices_are_independent_and_reflected_when_reopening_settings() {
        use crate::{app::App, runtime::worker::Engine};

        let mut app = App::with_profile(Engine::Real, None);
        let _ = app.update(Message::SettingsNotification(
            NotificationKind::Completed,
            false,
        ));
        assert_eq!(app.preferences.notifications, [true; 4]);
        let _ = app.update(Message::Preferences);
        let _ = app.update(Message::SettingsPage(Page::Notifications));
        let _ = app.update(Message::SettingsNotification(
            NotificationKind::NetworkFailed,
            false,
        ));
        let _ = app.update(Message::SettingsNotification(
            NotificationKind::ActionRequired,
            false,
        ));
        assert_eq!(app.preferences.notifications, [true, false, true, false]);
        let _ = app.update(Message::CloseAdd);
        let _ = app.update(Message::Preferences);
        let editor = app.settings.as_ref().unwrap();
        assert_eq!(editor.values.notifications, app.preferences.notifications);
        assert!(!editor.notification_test_failed);
        let _ = app.update(Message::SettingsPage(Page::Notifications));
        let _ = app.update(Message::SettingsNotification(
            NotificationKind::ActionRequired,
            true,
        ));
        assert_eq!(app.preferences.notifications, [true, false, true, true]);
    }

    #[test]
    fn settings_screen_renders_the_selected_sidebar_at_normal_and_compact_widths() {
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("the software renderer does not require asynchronous initialization");
        for (size, appearance) in [
            (Size::new(1110, 720), Appearance::Dark),
            (Size::new(660, 440), Appearance::Light),
        ] {
            let colors = *appearance.colors();
            let dimensions = Size::new(size.width as f32, size.height as f32);
            let bounds = Rectangle::with_size(dimensions);
            let mut previous_selection = 0;
            for page in Page::ALL {
                let mut editor = Editor::new(
                    Preferences {
                        theme: appearance,
                        ..Preferences::default()
                    },
                    Backend::OpenGl,
                    Category::Document,
                );
                editor.graphics_notice = (page == Page::Graphics).then(Instant::now);
                editor.page = page;
                let mut element = view(&editor, Language::Spanish.catalog(), colors, (&[], false));
                let widget = element.as_widget_mut();
                let mut tree = Tree::new(&*widget);
                let node = widget.layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(Size::ZERO, dimensions),
                );
                assert_eq!(node.size(), dimensions);
                widget.update(
                    &mut tree,
                    &Event::Window(iced::window::Event::RedrawRequested(
                        iced::time::Instant::now(),
                    )),
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut Vec::new()),
                    &bounds,
                );
                renderer.reset(bounds);
                widget.draw(
                    &tree,
                    &mut renderer,
                    &Theme::Dark,
                    &Style {
                        text_color: color(colors.text),
                    },
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &bounds,
                );
                let screenshot = renderer.screenshot(size, 1.0, Color::TRANSPARENT);
                if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                    let path = std::path::PathBuf::from(folder)
                        .join(format!("settings-{}-{page:?}.rgba", size.width));
                    std::fs::write(path, &screenshot).unwrap();
                }
                let pixel = |x: u32, y: u32| {
                    let offset = ((y * size.width + x) * 4) as usize;
                    &screenshot[offset..offset + 3]
                };
                assert_eq!(pixel(6, size.height / 2), colors.background);
                assert_eq!(pixel(27, size.height / 2), colors.bar);
                let selected = (65..size.height - 64)
                    .find(|y| pixel(58, *y) == colors.selected)
                    .expect("selected section is rendered on the left");
                assert!(selected > previous_selection);
                previous_selection = selected;
            }
        }
    }
}
