use super::{flat_input, marquee::ellipsized_label};
use crate::{
    app::{
        Message,
        schedule_time::{Recurrence, ScheduleForm},
    },
    color,
    ui::views::control_style,
};
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, row, text},
};
use radiance_desktop::{i18n::Language, theme::Colors};

fn tr(language: Language, en: &'static str, es: &'static str) -> &'static str {
    if language == Language::Spanish {
        es
    } else {
        en
    }
}

fn recurrence_label(recurrence: Recurrence, language: Language) -> &'static str {
    match recurrence {
        Recurrence::Once => tr(language, "Once", "Una vez"),
        Recurrence::Daily => tr(language, "Daily", "Cada día"),
        Recurrence::Weekly => tr(language, "Weekly", "Cada semana"),
    }
}

pub(crate) const HOURS_FIELD: &str = "schedule-hour";

fn month_name(form: &ScheduleForm, language: Language) -> &'static str {
    const MONTHS_EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const MONTHS_ES: [&str; 12] = [
        "Enero",
        "Febrero",
        "Marzo",
        "Abril",
        "Mayo",
        "Junio",
        "Julio",
        "Agosto",
        "Septiembre",
        "Octubre",
        "Noviembre",
        "Diciembre",
    ];
    let months = if language == Language::Spanish {
        MONTHS_ES
    } else {
        MONTHS_EN
    };
    months[(form.month() - 1) as usize]
}

pub(super) fn controls<'a>(
    form: &'a ScheduleForm,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let month = month_name(form, language);
    let nav = |label, delta| {
        button(text(label).size(15))
            .on_press(Message::ScheduleMonth(delta))
            .style(move |_, status| control_style(colors, status, false))
    };
    let mut calendar = column![
        row![
            nav("‹", -1),
            text(format!("{month} {}", form.year()))
                .size(15)
                .width(Length::Fill)
                .align_x(Alignment::Center),
            nav("›", 1),
        ]
        .spacing(5)
        .align_y(Alignment::Center)
    ]
    .spacing(2);
    let mut headers = row![].spacing(2).width(Length::Fill);
    let weekdays = if language == Language::Spanish {
        ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"]
    } else {
        ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
    };
    for weekday in weekdays {
        headers = headers.push(
            container(text(weekday).size(12).color(color(colors.muted))).center_x(Length::Fill),
        );
    }
    calendar = calendar.push(headers);
    for week in 0..(form.leading_days() + form.days_in_month()).div_ceil(7) {
        let mut line = row![].spacing(2).width(Length::Fill);
        for weekday in 0..7 {
            let slot = week * 7 + weekday;
            let day = slot
                .checked_sub(form.leading_days())
                .map(|day| day + 1)
                .filter(|&day| day <= form.days_in_month());
            let cell: Element<'_, Message> = if let Some(day) = day {
                let selected = form.selected_day() == Some(day);
                button(container(text(day.to_string()).size(13)).center(Length::Fill))
                    .padding(0)
                    .width(Length::Fill)
                    .height(26)
                    .style(move |_, status| control_style(colors, status, selected))
                    .on_press(Message::ScheduleDay(day))
                    .into()
            } else {
                Space::new().width(Length::Fill).height(26).into()
            };
            line = line.push(cell);
        }
        calendar = calendar.push(line);
    }

    let mut clock = row![clock_input(form.clock_text(), colors)]
        .spacing(4)
        .align_y(Alignment::Center);
    if form.is_12_hour() {
        for (label, pm) in [("AM", false), ("PM", true)] {
            let selected = form.is_pm() == pm;
            clock = clock.push(
                button(text(label).size(13))
                    .padding([4, 3])
                    .style(move |_, status| control_style(colors, status, selected))
                    .on_press(Message::ScheduleMeridiem(pm)),
            );
        }
    }

    let recurrence = [Recurrence::Once, Recurrence::Daily, Recurrence::Weekly]
        .into_iter()
        .fold(row![].spacing(4), |row, option| {
            let selected = option == form.recurrence();
            row.push(
                button(text(recurrence_label(option, language)).size(13))
                    .padding([4, 6])
                    .style(move |_, status| control_style(colors, status, selected))
                    .on_press(Message::ScheduleRecurrence(option)),
            )
        });

    column![
        calendar,
        container(clock.wrap().align_x(Alignment::Center)).center_x(Length::Fill),
        container(recurrence.wrap().align_x(Alignment::Center)).center_x(Length::Fill),
        text(summary(form, language))
            .size(13)
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .color(color(colors.muted)),
        text(tr(
            language,
            "If Radiance is closed at that time, the download will start after you reopen it.",
            "Si Radiance está cerrado a esa hora, la descarga empezará al volver a abrirlo.",
        ))
        .size(12)
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .color(color(colors.muted))
    ]
    .width(Length::Fill)
    .spacing(6)
    .max_width(350)
    .into()
}

fn summary(form: &ScheduleForm, language: Language) -> String {
    if form.valid_fields() {
        let meridiem = if form.is_12_hour() {
            if form.is_pm() { " PM" } else { " AM" }
        } else {
            ""
        };
        format!(
            "{} {} {} {} · {:0>2}:{:0>2}{meridiem}",
            tr(language, "Local time:", "Hora local:"),
            form.selected_day().unwrap_or_default(),
            month_name(form, language),
            form.year(),
            form.hour(),
            form.minute(),
        )
    } else {
        tr(
            language,
            "Choose a date and enter a valid time.",
            "Elige una fecha e introduce una hora válida.",
        )
        .to_owned()
    }
}

pub(super) fn selected<'a>(
    form: &ScheduleForm,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    row![
        text(format!(
            "{} · {}",
            summary(form, language),
            recurrence_label(form.recurrence(), language)
        ))
        .size(13)
        .color(color(colors.muted)),
        super::dialog_button(tr(language, "Change", "Cambiar"), colors)
            .on_press(Message::EditScheduleTime),
    ]
    .spacing(4)
    .wrap()
    .into()
}

pub(crate) fn editor(
    form: &ScheduleForm,
    invalid_time: bool,
    language: Language,
    colors: Colors,
) -> Element<'_, Message> {
    iced::widget::responsive(move |viewport| {
        editor_content(form, invalid_time, language, colors, viewport)
    })
    .into()
}

fn editor_content(
    form: &ScheduleForm,
    invalid_time: bool,
    language: Language,
    colors: Colors,
    viewport: iced::Size,
) -> Element<'_, Message> {
    use super::{
        ACTION_HEIGHT, controls::ACTION_WIDTH, dialog_button, flat_scrollbar,
        modal::modal_panel_with_insets,
    };
    use crate::ui::{components::hatched_rule, views::HEADING};

    const PANEL_WIDTH: u16 = 460;
    const GAP: f32 = 8.0;
    let compact = viewport.width < 400.0 || viewport.height < 350.0;
    let (panel_padding, window_padding) = if compact { (10, 8) } else { (22, 16) };
    let frame_inset = 2.0 * f32::from(panel_padding + window_padding);
    let action_width = if compact { 108.0 } else { ACTION_WIDTH };

    let mut content = column![
        text(tr(language, "Schedule download", "Programar descarga"))
            .font(HEADING)
            .size(if compact { 21 } else { 28 })
            .width(Length::Fill)
            .align_x(Alignment::Center),
        hatched_rule(colors),
        container(controls(form, language, colors)).center_x(Length::Fill),
    ]
    .spacing(if compact { 6 } else { 10 });
    if invalid_time {
        content = content.push(
            text(tr(
                language,
                "Choose a future local time that exists and is not ambiguous.",
                "Elige una hora local futura que exista y no sea ambigua.",
            ))
            .size(13)
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .color(color(colors.error)),
        );
    }

    let cancel = dialog_button(tr(language, "Cancel", "Cancelar"), colors)
        .on_press(Message::CancelScheduleTime)
        .width(action_width);
    let apply = dialog_button(tr(language, "Apply", "Aplicar"), colors)
        .on_press_maybe(form.valid_fields().then_some(Message::ApplyScheduleTime))
        .width(action_width);
    let stacked = viewport.width < frame_inset + action_width * 2.0 + GAP;
    let footer_height = if stacked {
        ACTION_HEIGHT * 2.0 + GAP
    } else {
        ACTION_HEIGHT
    };
    let footer: Element<'_, Message> = if stacked {
        column![cancel, apply].spacing(GAP).into()
    } else {
        row![cancel, apply].spacing(GAP).into()
    };
    let available = (viewport.height - frame_inset - footer_height - GAP).max(0.0);
    // The calendar shrinks to its content until the viewport needs scrolling.
    // Keep the actions outside the scroll area even at short window heights.
    let body = container(
        iced::widget::scrollable(content)
            .width(Length::Fill)
            .spacing(4)
            .style(flat_scrollbar(colors)),
    )
    .max_height(available);
    modal_panel_with_insets(
        column![body, container(footer).center_x(Length::Fill)]
            .spacing(GAP)
            .into(),
        colors,
        PANEL_WIDTH,
        panel_padding,
        window_padding,
    )
}

// An explicit local name takes priority. For a folder use only a verified
// response header, never a guessed URL segment or any URL credentials.
pub(crate) fn queue_name(job: &crate::profile::scheduled::Scheduled, language: Language) -> String {
    use std::{ffi::OsStr, path::Path};
    let explicit = (!job.configured_destination)
        .then(|| Path::new(&job.destination).file_name())
        .flatten();
    if let Some(name) = explicit {
        return crate::ui::picker::display(name);
    }
    job.name_probe
        .as_ref()
        .and_then(|name| name.clone())
        .or_else(|| radiance_http::suggested_filename(&job.url).ok())
        .map_or_else(
            || tr(language, "File name pending", "Nombre pendiente").to_owned(),
            |name| crate::ui::picker::display(OsStr::new(&name)),
        )
}

fn queue_deadline(label: &str, language: Language) -> String {
    let Some((day, time)) = label.split_once(' ') else {
        return label.to_owned();
    };
    let Ok(day) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return label.to_owned();
    };
    let pattern = tr(language, "%Y-%m-%d", "%d/%m/%Y");
    format!("{} · {time}", day.format(pattern))
}

const QUEUE_REMOVE: (&str, &str) = ("Remove", "Quitar de la cola");
const QUEUE_CLOSE: (&str, &str) = ("Close", "Cerrar");

pub(crate) fn queue<'a>(
    jobs: &'a [crate::profile::scheduled::Scheduled],
    running: &'a std::collections::HashSet<radiance_core::download::DownloadId>,
    labels: &'a std::collections::HashMap<u64, String>,
    name: impl Fn(
        &crate::profile::scheduled::Scheduled,
    ) -> (String, Option<crate::app::SiteCredentialStatus>)
    + 'a,
    write_error: bool,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    iced::widget::responsive(move |viewport| {
        queue_content(
            jobs,
            running,
            labels,
            &name,
            write_error,
            (language, colors),
            viewport,
        )
    })
    .into()
}

fn queue_content<'a>(
    jobs: &'a [crate::profile::scheduled::Scheduled],
    running: &std::collections::HashSet<radiance_core::download::DownloadId>,
    labels: &std::collections::HashMap<u64, String>,
    name: impl Fn(
        &crate::profile::scheduled::Scheduled,
    ) -> (String, Option<crate::app::SiteCredentialStatus>),
    write_error: bool,
    (language, colors): (Language, Colors),
    viewport: iced::Size,
) -> Element<'a, Message> {
    use super::{ACTION_HEIGHT, dialog_actions, dialog_button, flat_scrollbar, modal_panel};
    use crate::ui::{components::hatched_rule, views::HEADING};
    let compact = viewport.width < 400.0 || viewport.height < 350.0;
    let mut content = column![
        text(format!(
            "{} ({})",
            tr(language, "Download queue", "Cola de descargas"),
            jobs.len()
        ))
        .font(HEADING)
        .size(if compact { 21 } else { 28 }),
        hatched_rule(colors),
    ]
    .width(Length::Fill)
    .spacing(if compact { 6 } else { 10 });
    if write_error {
        content = content.push(
            text(tr(
                language,
                "Radiance could not save changes to scheduled downloads.",
                "Radiance no pudo guardar los cambios de las descargas programadas.",
            ))
            .size(13)
            .color(color(colors.error)),
        );
    }
    if jobs.is_empty() {
        content = content.push(
            text(tr(
                language,
                "The download queue is empty.",
                "La cola de descargas está vacía.",
            ))
            .size(15),
        );
    }
    for (index, job) in jobs.iter().enumerate() {
        if index > 0 {
            content = content.push(hatched_rule(colors));
        }
        let id = radiance_core::download::DownloadId(job.id);
        let active = running.contains(&id);
        let (name, credentials) = name(job);
        let awaits_credentials = credentials == Some(crate::app::SiteCredentialStatus::Required);
        let target = crate::ui::picker::display(std::ffi::OsStr::new(&job.destination));
        let when = labels.get(&job.id).cloned().unwrap_or_else(|| {
            i64::try_from(job.when)
                .ok()
                .and_then(|value| chrono::DateTime::from_timestamp(value, 0))
                .map_or_else(
                    || "—".to_owned(),
                    |at| at.format("%Y-%m-%d %H:%M UTC").to_string(),
                )
        });
        let status = if let Some(credentials) = credentials {
            credentials.label(language)
        } else if active {
            tr(language, "In progress", "En curso")
        } else if job.launched {
            tr(language, "Needs attention", "Requiere atención")
        } else {
            tr(language, "Queued", "En cola")
        };
        let details = if job.when == 0 {
            status.to_owned()
        } else {
            format!(
                "{} · {} · {status}",
                queue_deadline(&when, language),
                recurrence_label(job.recurrence, language)
            )
        };
        let mut item = column![
            ellipsized_label(name, 16.0, 23.0, None),
            ellipsized_label(
                format!("{}: {target}", tr(language, "Destination", "Destino")),
                13.0,
                19.0,
                Some(color(colors.muted)),
            ),
            text(details).size(13).color(color(colors.muted)),
        ]
        .spacing(3);
        if !active || awaits_credentials {
            let mut actions = Vec::new();
            if awaits_credentials {
                actions.push(
                    dialog_button(tr(language, "Sign in", "Iniciar sesión"), colors)
                        .on_press(Message::OpenSiteCredentials(id)),
                );
            } else if job.launched {
                actions.push(
                    dialog_button(tr(language, "Retry", "Reintentar"), colors)
                        .on_press(Message::RetryScheduled(job.id)),
                );
            }
            actions.push(
                dialog_button(tr(language, QUEUE_REMOVE.0, QUEUE_REMOVE.1), colors)
                    .on_press(Message::CancelScheduled(job.id)),
            );
            item = item.push(dialog_actions(actions));
        }
        content = content.push(item);
    }
    const FOOTER_GAP: f32 = 8.0;
    // Match modal_panel's inner padding (22) and outer inset (16). A capped
    // Shrink scrollable keeps short queues compact without stealing space from
    // the close action when the body actually needs to scroll.
    const FRAME_HEIGHT: f32 = 2.0 * (22.0 + 16.0);
    let available = (viewport.height - FRAME_HEIGHT - ACTION_HEIGHT - FOOTER_GAP).max(0.0);
    let body = container(
        iced::widget::scrollable(content)
            .width(Length::Fill)
            .spacing(4)
            .style(flat_scrollbar(colors)),
    )
    .max_height(available.min(500.0));
    let footer = container(
        dialog_button(tr(language, QUEUE_CLOSE.0, QUEUE_CLOSE.1), colors)
            .on_press(Message::CloseScheduled),
    )
    .align_x(Alignment::End)
    .width(Length::Fill);
    modal_panel(
        column![body, footer].spacing(FOOTER_GAP).into(),
        colors,
        570,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Renderer, Size,
        advanced::{layout, renderer::Headless, widget::Tree},
        futures::FutureExt,
    };
    use radiance_desktop::theme::Appearance;

    #[test]
    fn queue_shrinks_for_two_items_and_keeps_close_reachable_in_a_small_window() {
        use crate::profile::scheduled::Scheduled;
        use iced::{
            Event, Point, Rectangle,
            advanced::{Layout, Shell, clipboard, mouse},
        };

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let jobs = (0..12)
            .map(|id| Scheduled {
                id,
                when: 0,
                recurrence: Recurrence::Once,
                url: "https://example.test/test.zip".into(),
                destination: "/downloads".into(),
                description: String::new(),
                category: None,
                configured_destination: true,
                launched: false,
                name_probe: None,
                browser: None,
            })
            .collect::<Vec<_>>();
        let running = std::collections::HashSet::new();
        let labels = std::collections::HashMap::new();
        for (count, size) in [(2, Size::new(1120.0, 900.0)), (12, Size::new(330.0, 220.0))] {
            let mut element = queue(
                &jobs[..count],
                &running,
                &labels,
                |_| ("test.zip".to_owned(), None),
                false,
                Language::Spanish,
                *Appearance::Dark.colors(),
            );
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let outer = Layout::new(&node).children().next().unwrap();
            let panel = outer.children().next().unwrap();
            let column = panel.children().next().unwrap();
            let mut sections = column.children();
            let body = sections.next().unwrap().bounds();
            let footer = sections.next().unwrap();
            let close = footer.children().next().unwrap().bounds();
            assert!(
                close.height >= 25.0 && close.y + close.height <= size.height,
                "{close:?}"
            );
            assert!((close.y - (body.y + body.height) - 8.0).abs() < 0.1);
            if count == 2 {
                assert!(panel.bounds().height < 400.0, "{:?}", panel.bounds());
            }
            let mut messages = Vec::new();
            let cursor = mouse::Cursor::Available(Point::new(close.x + 8.0, close.y + 8.0));
            let viewport = Rectangle::with_size(size);
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                widget.update(
                    &mut tree,
                    &Event::Mouse(event),
                    Layout::new(&node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &viewport,
                );
            }
            assert!(matches!(messages.as_slice(), [Message::CloseScheduled]));
        }
    }

    #[test]
    fn scheduled_row_names_and_actions_are_unambiguous() {
        use crate::profile::scheduled::Scheduled;
        let mut item = Scheduled {
            id: 1,
            when: 5,
            recurrence: Recurrence::Once,
            url: "https://example.test/manual.pdf?token=sensitive-fixture".into(),
            destination: "/downloads".into(),
            description: String::new(),
            category: None,
            configured_destination: true,
            launched: false,
            name_probe: None,
            browser: None,
        };
        assert_eq!(queue_name(&item, Language::Spanish), "manual.pdf");
        item.name_probe = Some(None);
        assert_eq!(queue_name(&item, Language::Spanish), "manual.pdf");
        item.name_probe = Some(Some("server.pdf".into()));
        assert_eq!(queue_name(&item, Language::Spanish), "server.pdf");
        item.configured_destination = false;
        item.destination = "/downloads/guide.pdf".into();
        assert_eq!(queue_name(&item, Language::English), "guide.pdf");
        assert_eq!(
            queue_deadline("2026-12-20 09:05 PM -04:00", Language::Spanish),
            "20/12/2026 · 09:05 PM -04:00"
        );
        for language in [Language::Spanish, Language::English] {
            assert_ne!(
                tr(language, QUEUE_CLOSE.0, QUEUE_CLOSE.1),
                tr(language, QUEUE_REMOVE.0, QUEUE_REMOVE.1),
            );
        }
    }

    #[test]
    fn schedule_editor_shrinks_to_calendar_and_keeps_actions_when_scrolling() {
        use iced::{
            Event, Point, Rectangle,
            advanced::{Layout, Shell, clipboard, mouse},
        };

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let form = ScheduleForm::new(crate::app::schedule_time::ClockFormat::H12);
        for (size, compact) in [
            (Size::new(1120.0, 900.0), false),
            (Size::new(330.0, 220.0), true),
        ] {
            let mut element = editor(&form, false, Language::Spanish, *Appearance::Dark.colors());
            let mut tree = Tree::new(element.as_widget());
            let widget = element.as_widget_mut();
            let node = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let outer = Layout::new(&node).children().next().unwrap();
            let panel = outer.children().next().unwrap();
            let column = panel.children().next().unwrap();
            let mut sections = column.children();
            let body = sections.next().unwrap();
            let scroll = body.children().next().unwrap();
            let content = scroll.children().next().unwrap().bounds();
            let footer = sections.next().unwrap();
            let actions = footer.children().next().unwrap();
            let cancel = actions.children().next().unwrap().bounds();
            assert!(
                (footer.bounds().y - (body.bounds().y + body.bounds().height) - 8.0).abs() < 0.1
            );
            assert!(footer.bounds().y + footer.bounds().height <= size.height);
            if compact {
                assert!(scroll.bounds().height >= 90.0);
                let apply = actions.children().nth(1).unwrap().bounds();
                assert!((apply.y - cancel.y).abs() < 0.1);
                assert!(content.height > scroll.bounds().height);
            } else {
                assert!((content.height - scroll.bounds().height).abs() < 0.1);
                assert!(panel.bounds().height < 560.0, "{:?}", panel.bounds());
            }
            let mut messages = Vec::new();
            let cursor = mouse::Cursor::Available(Point::new(cancel.x + 10.0, cancel.y + 10.0));
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                widget.update(
                    &mut tree,
                    &Event::Mouse(event),
                    Layout::new(&node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
            }
            assert!(matches!(messages.as_slice(), [Message::CancelScheduleTime]));
        }
    }

    #[test]
    fn calendar_cells_stay_inside_a_compact_modal() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("headless renderer");
        let form = ScheduleForm::new(crate::app::schedule_time::ClockFormat::H12);
        for language in [Language::English, Language::Spanish] {
            let mut controls = controls(&form, language, *Appearance::Dark.colors());
            let mut tree = Tree::new(controls.as_widget());
            let width = 224.0;
            let node = controls.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 600.0)),
            );
            let mut centered = self::controls(&form, language, *Appearance::Dark.colors());
            let mut centered_tree = Tree::new(centered.as_widget());
            let centered_node = centered.as_widget_mut().layout(
                &mut centered_tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(350.0, 600.0)),
            );
            let time = centered_node.children()[1].children()[0].bounds();
            assert!((2.0 * time.x + time.width - 350.0).abs() < 0.1, "{time:?}");
            let size = Size::new(330.0, 220.0);
            let mut dialog = editor(&form, false, language, *Appearance::Dark.colors());
            let mut dialog_tree = Tree::new(dialog.as_widget());
            let dialog_node = dialog.as_widget_mut().layout(
                &mut dialog_tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, size),
            );
            assert!(dialog_node.size().width <= size.width);
            assert!(dialog_node.size().height <= size.height);
            let outer = iced::advanced::Layout::new(&dialog_node)
                .children()
                .next()
                .unwrap();
            let panel = outer.children().next().unwrap();
            let column = panel.children().next().unwrap();
            let footer = column.children().nth(1).unwrap().bounds();
            assert!(footer.height >= 25.0, "{footer:?}");
            assert!(footer.y + footer.height <= size.height, "{footer:?}");
            let calendar = &node.children()[0];
            for week in calendar.children().iter().skip(2) {
                assert_eq!(week.children().len(), 7);
                for day in week.children() {
                    let bounds = day.bounds();
                    assert!(bounds.width > 0.0 && bounds.x + bounds.width <= width + 0.01);
                }
            }
        }
    }
}

fn clock_input(value: &str, colors: Colors) -> Element<'_, Message> {
    Element::new(ClockInput {
        value: value.to_owned(),
        input: flat_input("", value, colors)
            .id(HOURS_FIELD)
            .on_input(Message::ScheduleClock)
            .width(86),
    })
}

use iced::{
    Event, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer, text as advanced_text,
        widget::{Operation, Tree, tree},
    },
    keyboard,
    widget::text_input,
};

type ClockState = text_input::State<<Renderer as advanced_text::Renderer>::Paragraph>;

struct ClockInput<'a> {
    value: String,
    input: text_input::TextInput<'a, Message>,
}

impl Widget<Message, Theme, Renderer> for ClockInput<'_> {
    fn tag(&self) -> tree::Tag {
        self.input.tag()
    }
    fn state(&self) -> tree::State {
        self.input.state()
    }
    fn size(&self) -> Size<Length> {
        Widget::size(&self.input)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        Widget::layout(&mut self.input, tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.input.operate(tree, layout, renderer, operation);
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
            && matches!(event, Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Backspace),
                modifiers, ..
            }) if modifiers.is_empty())
            && self.value.is_ascii()
        {
            let state = tree.state.downcast_mut::<ClockState>();
            let value = text_input::Value::new(&self.value);
            if state.is_focused()
                && let text_input::cursor::State::Index(index) = state.cursor().state(&value)
                && index >= 2
                && self.value.as_bytes().get(index - 1) == Some(&b':')
            {
                // Skip the separator and let Iced delete the preceding digit
                // with the same event. Native selection/shortcuts are untouched.
                state.move_cursor_to(index - 1);
            }
        }
        self.input.update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        Widget::draw(
            &self.input,
            tree,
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
        self.input
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
}

#[cfg(test)]
#[test]
fn clock_backspace_uses_native_editing_across_the_separator() {
    use iced::{
        Font, Pixels, Point,
        advanced::{clipboard, renderer::Headless},
        futures::FutureExt,
    };
    let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
        .now_or_never()
        .flatten()
        .expect("headless renderer");
    for (value, position, selection, expected) in [
        ("12:34", 5, None, "12:3"),
        ("12:34", 3, None, "1:34"),
        ("12:34", 5, Some((3, 5)), "12:"),
        ("12:", 3, None, "1:"),
    ] {
        let mut field = clock_input(value, *radiance_desktop::theme::Appearance::Dark.colors());
        let mut tree = Tree::new(field.as_widget());
        let state = tree.state.downcast_mut::<ClockState>();
        state.focus();
        state.move_cursor_to(position);
        if let Some((start, end)) = selection {
            state.select_range(start, end);
        }
        let viewport = Rectangle::with_size(Size::new(220., 60.));
        let widget = field.as_widget_mut();
        let layout = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let key = keyboard::Key::Named(keyboard::key::Named::Backspace);
        let mut messages = Vec::new();
        widget.update(
            &mut tree,
            &Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Backspace),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
            Layout::new(&layout),
            mouse::Cursor::Available(Point::ORIGIN),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(matches!(&messages[..], [Message::ScheduleClock(actual)] if actual == expected));
    }
}
