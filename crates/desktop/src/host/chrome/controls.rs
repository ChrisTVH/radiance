//! Shared square controls and the editable page address.
use super::*;
use crate::ui::{dialogs::picker_icons::Glyph, interaction::control, style::control_border};
use iced::widget::{text_input, tooltip};
use radiance_desktop::theme::Rgb;

pub(super) fn hatch(colors: Colors) -> Element<'static, Event> {
    ui::components::hatched_rule(colors).map(|_| Event::Dismiss)
}
pub(super) fn card(colors: Colors) -> container::Style {
    container::Style {
        background: Some(color(colors.panel).into()),
        text_color: Some(color(colors.text)),
        border: control_border(color(colors.rule), 1.),
        snap: true,
        ..Default::default()
    }
}
fn home_padding(v: View<'_>) -> [u16; 2] {
    let compact = if v.expanded {
        !v.regular
    } else {
        v.history_search.map_or(!v.regular, |(_, compact)| compact)
    };
    // Identical height and inset to history::search_and_sort.
    if compact { [4, 6] } else { [9, 11] }
}

/// A visual-only address field while authenticated tab inventory is pending.
/// No text-input widget or synthetic tab identity can acquire focus or submit.
pub(super) fn pending_field<'a>(v: View<'a>) -> Element<'a, Event> {
    let c = v.colors;
    let prompt = v.language.catalog().browser_ui_address_prompt.as_ref();
    let label =
        ui::dialogs::marquee::ellipsized_label(prompt.to_owned(), 16., 20., Some(color(c.muted)))
            .map(|_| Event::Dismiss);
    let line = row![Glyph::Search.text(16.).color(color(c.muted)), label]
        .spacing(5)
        .height(20)
        .align_y(Alignment::Center);
    let field = container(line)
        .width(Length::Fill)
        .padding(home_padding(v))
        .style(move |_| container::Style {
            background: Some(color(c.background).into()),
            border: control_border(color(c.rule), 1.),
            snap: true,
            ..Default::default()
        });
    let mut semantic = Semantic::new("radiance-browser-pending-address", Role::TextInput, prompt);
    semantic.disabled = true;
    describe(field, semantic)
}

pub(super) fn field<'a>(
    state: &'a State,
    v: View<'a>,
    tab: &'a ChromeTab,
    home: bool,
    show_prompt: bool,
) -> Element<'a, Event> {
    let c = v.colors;
    let id = tab.id;
    let field_id = state::input_id(id);
    let control = text_input(
        if show_prompt {
            v.language.catalog().browser_ui_address_prompt.as_ref()
        } else {
            ""
        },
        state.draft(tab),
    )
    .id(field_id.clone())
    .padding(if home {
        home_padding(v)
    } else {
        [geometry::TOOLBAR_VERTICAL_PADDING, 8]
    })
    .size(if home { 16 } else { 14 })
    .line_height(iced::Pixels(if home { 20. } else { 18. }))
    .on_input_maybe((!v.blocked).then_some(move |s| Event::Edit(id, s)))
    .on_submit_maybe((!v.blocked && v.ready).then_some(Event::Submit(id)))
    .style(move |_, status| text_input::Style {
        background: color(c.background).into(),
        border: control_border(
            color(if matches!(status, text_input::Status::Focused { .. }) {
                c.action
            } else {
                c.rule
            }),
            1.,
        ),
        icon: color(c.muted),
        placeholder: color(c.muted),
        value: color(c.text),
        selection: color(c.selected),
    });
    let control = if home {
        control.icon(crate::ui::dialogs::picker_icons::search_icon())
    } else {
        control
    };
    let control: Element<_> = control.into();
    let control = if home {
        control
    } else {
        address_preview::wrap(control, &tab.uri, state.draft(tab), c)
    };
    let control = if v.blocked {
        control
    } else {
        crate::ui::dialogs::text_context::browser_address_context(
            tab.id,
            control,
            state.draft(tab),
            v.language.catalog(),
            c,
        )
    };
    describe(
        control,
        Semantic::new(
            field_id,
            Role::TextInput,
            v.language.catalog().browser_ui_address_prompt.as_ref(),
        ),
    )
}
pub(super) fn hint<'a>(
    control: impl Into<Element<'a, Event>>,
    label: &'a str,
    c: Colors,
) -> Element<'a, Event> {
    tooltip(
        control,
        text(label).size(13).color(color(c.text)),
        tooltip::Position::Bottom,
    )
    .padding(6)
    .gap(6)
    .delay(std::time::Duration::from_millis(450))
    .style(move |_| card(c))
    .into()
}
pub(super) fn square<'a>(
    icon: impl Into<Element<'a, Event>>,
    width: f32,
    action: Option<Event>,
    semantic: Semantic,
    c: Colors,
) -> Element<'a, Event> {
    control(
        button(container(icon).center(Length::Fill))
            .width(width)
            .height(u32::from(geometry::TOOLBAR_HEIGHT))
            .padding(0)
            .style(move |_, s| ui::views::control_style(c, s, false)),
        action,
        semantic,
        c,
    )
}
pub(super) fn toolbar<'a>(state: &'a State, v: View<'a>, tab: &'a ChromeTab) -> Element<'a, Event> {
    let c = v.colors;
    let l = v.language.catalog();
    let id = tab.id;
    let button = |glyph: Glyph, enabled, action, control: &'static str, label: &'a str| {
        hint(
            square(
                glyph.text(16.),
                34.,
                (enabled && !v.blocked).then_some(Event::Action(action)),
                Semantic::new(
                    format!("radiance-browser-{control}-{id}"),
                    Role::Button,
                    label,
                ),
                c,
            ),
            label,
            c,
        )
    };
    let back = button(
        Glyph::Back,
        tab.can_back,
        ChromeAction::Back(id),
        "back",
        l.browser_ui_navigate_back.as_ref(),
    );
    let forward = button(
        Glyph::Forward,
        tab.can_forward,
        ChromeAction::Forward(id),
        "forward",
        l.browser_ui_navigate_forward.as_ref(),
    );
    let reload = if tab.loading {
        hint(
            square(
                text("×").size(19),
                34.,
                (!v.blocked).then_some(Event::Action(ChromeAction::Stop(id))),
                Semantic::new(
                    format!("radiance-browser-stop-{id}"),
                    Role::Button,
                    l.proxy_cancel.as_ref(),
                ),
                c,
            ),
            l.proxy_cancel.as_ref(),
            c,
        )
    } else {
        button(
            Glyph::Refresh,
            true,
            ChromeAction::Reload(id),
            "reload",
            l.browser_ui_reload.as_ref(),
        )
    };
    row![back, forward, reload, field(state, v, tab, false, true)]
        .spacing(2)
        .align_y(Alignment::Center)
        .into()
}

pub(super) fn swatch(rgb: Rgb, w: f32, h: f32) -> Element<'static, Event> {
    container(Space::new())
        .width(w)
        .height(h)
        .style(move |_| container::Style::default().background(color(rgb)))
        .into()
}
