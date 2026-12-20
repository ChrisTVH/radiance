mod lanes;
mod track;

use lanes::{connection_count, lanes_view, visible_lane_count};
use track::{Amounts, Track};

use crate::{
    app::Message,
    color,
    ui::components::hatched_rule,
    ui::telemetry::LaneSample,
    ui::views::{HEADING, flat_scrollbar},
};
use iced::{
    Alignment, Border, Color, Element, Length, Pixels,
    widget::{Space, column, container, row, rule, scrollable, text},
};
use radiance_desktop::{
    MAX_CONNECTIONS,
    i18n::{ByteUnits, Language},
    resume::CHECKPOINT_BYTES,
    theme::Colors,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Receiving,
    Waiting,
    Stopped,
    Completed,
}

pub(crate) struct Snapshot<'a> {
    pub name: &'a str,
    pub status: &'a str,
    pub received: u64,
    pub units: ByteUnits,
    pub connections: u8,
    pub lanes: Option<[Option<LaneSample>; MAX_CONNECTIONS]>,
    pub total: Option<u64>,
    pub checkpoint: Option<u64>,
    pub speed: Option<u64>,
    pub remaining: Option<Duration>,
    pub diagnostic: Option<String>,
    pub diagnostic_is_warning: bool,
    pub mode: Mode,
    pub show_details: bool,
    pub can_pause: bool,
    pub can_resume: bool,
    pub can_change_link: bool,
    pub can_cancel: bool,
    pub show_redownload: bool,
    pub can_redownload: bool,
}

fn localized(language: Language, english: &'static str, spanish: &'static str) -> &'static str {
    match language {
        Language::English => english,
        Language::Spanish => spanish,
    }
}

pub(crate) fn view<'a>(
    snapshot: Snapshot<'a>,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    let label = |en, es| localized(language, en, es);
    let amounts = Amounts::from(&snapshot);
    let bytes = |n: Option<u64>| {
        n.map_or_else(
            || "—".to_owned(),
            |n| language.format_byte_size(n, snapshot.units),
        )
    };
    let speed = snapshot.speed.map_or_else(
        || "—".to_owned(),
        |n| language.format_byte_rate(n, snapshot.units),
    );
    let remaining = snapshot.remaining.map_or_else(
        || "—".to_owned(),
        |duration| language.format_duration(duration),
    );
    let percent = amounts.percent().map_or_else(
        || label("Unknown size", "Tamaño desconocido").to_owned(),
        |value| format!("{value}%"),
    );
    let status_color = match snapshot.mode {
        Mode::Receiving => colors.action,
        Mode::Waiting => colors.warning,
        Mode::Completed => colors.success,
        Mode::Stopped if snapshot.diagnostic.is_some() && !snapshot.diagnostic_is_warning => {
            colors.error
        }
        Mode::Stopped => colors.muted,
    };

    let mut form = column![
        text(label("Download progress", "Progreso de descarga"))
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
        text(snapshot.name).size(19).line_height(Pixels(25.0)),
        row![
            text(snapshot.status)
                .size(14)
                .line_height(Pixels(23.0))
                .width(Length::Fill)
                .color(color(status_color)),
            text(percent)
                .size(14)
                .line_height(Pixels(23.0))
                .color(color(colors.muted)),
        ]
        .align_y(Alignment::Center)
        .spacing(12),
        Element::new(Track { amounts, colors }),
        row![
            stat(
                label("File size", "Tamaño total"),
                bytes(snapshot.total),
                colors
            ),
            stat(
                label("Downloaded", "Transferido"),
                bytes(Some(snapshot.received)),
                colors
            ),
        ]
        .spacing(12),
        row![
            stat(label("Transfer speed", "Velocidad"), speed, colors),
            stat(
                label("Time remaining", "Tiempo restante"),
                remaining,
                colors
            ),
        ]
        .spacing(12),
    ]
    .spacing(8);

    if let Some(diagnostic) = snapshot.diagnostic {
        let diagnostic_color = if snapshot.diagnostic_is_warning || snapshot.mode == Mode::Completed
        {
            colors.warning
        } else {
            status_color
        };
        form = form.push(
            text(diagnostic)
                .size(13)
                .line_height(Pixels(16.0))
                .color(color(diagnostic_color)),
        );
    }

    form = form.push(rule::horizontal(1).style(move |theme| rule::Style {
        color: color(colors.rule),
        snap: true,
        ..rule::default(theme)
    }));
    if snapshot.show_details {
        let downloaded = if snapshot.mode == Mode::Completed {
            label("Saved", "Guardado")
        } else {
            label("Transferred", "Transferido")
        };
        let legend = row![
            key(
                if amounts.has_checkpoint() {
                    label("Saved for resuming", "Guardado para reanudar")
                } else {
                    downloaded
                },
                colors.bar,
                colors
            ),
            key(
                label("Not yet saved", "Sin guardar"),
                colors.warning,
                colors
            ),
            key(
                label("Left to download", "Por descargar"),
                colors.rule,
                colors
            ),
        ]
        .spacing(9);
        let details = match (snapshot.mode, snapshot.checkpoint) {
            (Mode::Completed, _) => {
                label("The file has been saved.", "El archivo se ha guardado.").to_owned()
            }
            (_, Some(checkpoint)) => format!(
                "{}: {}",
                label("Saved for resuming", "Guardado para reanudar"),
                language.format_byte_size(checkpoint.min(snapshot.received), snapshot.units),
            ),
            (_, None) => label(
                "No verified resume checkpoint.",
                "No hay un punto de reanudación verificado.",
            )
            .to_owned(),
        };
        let mut detail_content = column![
            text(label("Transfer details", "Detalles de transferencia"))
                .font(HEADING)
                .size(18),
            row![
                text(label("Transfer", "Transferencia"))
                    .size(12)
                    .color(color(colors.muted)),
                text(connection_count(language, snapshot.connections)).size(15),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            legend.wrap(),
            text(details).size(13).color(color(colors.muted)),
        ]
        .spacing(8);
        if amounts.has_checkpoint() {
            let cadence = language.format_byte_size(CHECKPOINT_BYTES, snapshot.units);
            detail_content = detail_content.push(
                text(match language {
                    Language::English => format!("Updates every {cadence} and when paused."),
                    Language::Spanish => format!("Se actualiza cada {cadence} y al pausar."),
                })
                .size(12)
                .color(color(colors.muted)),
            );
        }
        if let (Some(lanes), Some(count)) =
            (snapshot.lanes, visible_lane_count(snapshot.connections))
        {
            detail_content = detail_content.push(lanes_view(
                lanes,
                count,
                snapshot.mode,
                language,
                snapshot.units,
                colors,
            ));
        }
        form = form.push(detail_content);
    }
    let mut actions = row![
        super::dialog_button(
            if snapshot.show_details {
                label("Hide details", "Ocultar detalles")
            } else {
                label("Show details", "Mostrar detalles")
            },
            colors,
        )
        .width(148)
        .on_press(Message::ToggleProgressDetails),
    ]
    .spacing(5)
    .align_y(Alignment::Center);
    let action_width = 118.0;
    if snapshot.can_pause || snapshot.can_resume {
        let (title, message) = if snapshot.can_pause {
            (label("Pause", "Pausar"), Message::Pause)
        } else {
            (label("Resume", "Reanudar"), Message::Resume)
        };
        actions = actions.push(
            super::dialog_button(title, colors)
                .width(action_width)
                .on_press(message),
        );
    }
    if snapshot.show_redownload {
        actions = actions.push(
            super::dialog_button(language.catalog().redownload_missing, colors)
                .width(165)
                .on_press_maybe(
                    snapshot
                        .can_redownload
                        .then_some(Message::RedownloadMissing),
                ),
        );
    }
    if snapshot.can_change_link {
        actions = actions.push(
            super::dialog_button(label("Change link", "Cambiar enlace"), colors)
                .width(action_width)
                .on_press(Message::OfferReplacement),
        );
    }
    if snapshot.can_cancel {
        actions = actions.push(
            super::dialog_button(label("Delete", "Eliminar"), colors)
                .width(action_width)
                .on_press(Message::ShowDelete),
        );
    }
    actions = actions.push(
        super::dialog_button(label("Close", "Cerrar"), colors)
            .width(action_width)
            .on_press(Message::CloseAdd),
    );
    let footer = actions.width(Length::Fill).wrap().align_x(Alignment::End);
    progress_modal(form.into(), footer.into(), colors)
}

fn progress_modal<'a>(
    form: Element<'a, Message>,
    footer: Element<'a, Message>,
    colors: Colors,
) -> Element<'a, Message> {
    // Natural height by default. If the window is genuinely too short,
    // scroll the whole form so its actions remain reachable.
    let body = scrollable(column![form, footer].spacing(11))
        .height(Length::Shrink)
        .style(flat_scrollbar(colors));
    let panel = container(body)
        .padding(22)
        .width(Length::Fill)
        .max_width(680)
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: Border {
                color: color(colors.rule),
                width: 1.0,
                radius: 0.0.into(),
            },
            snap: true,
            ..container::Style::default()
        });
    container(panel)
        .center(Length::Fill)
        .padding(16)
        .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
        .into()
}

fn stat(label: &'static str, value: String, colors: Colors) -> Element<'static, Message> {
    column![
        text(label).size(12).color(color(colors.muted)),
        text(value).size(17).line_height(Pixels(23.0)),
    ]
    .spacing(2)
    .width(Length::FillPortion(1))
    .into()
}

fn key(label: &'static str, swatch: [u8; 3], colors: Colors) -> Element<'static, Message> {
    row![
        container(Space::new().width(12).height(8))
            .style(move |_| container::Style::default().background(color(swatch))),
        text(label)
            .size(12)
            .wrapping(text::Wrapping::None)
            .color(color(colors.muted)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::lanes::lane_viewport_height;
    use super::*;
    use iced::{
        Renderer, Size,
        advanced::{layout, widget::Tree},
    };

    #[test]
    fn progress_dialog_shrinks_without_an_outer_scrollbar_and_grows_with_details() {
        use iced::{Font, advanced::renderer::Headless, futures::FutureExt};

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer must initialize without a display");
        let colors = *radiance_desktop::theme::Appearance::Dark.colors();
        let layout = |size: Size, show_details, connections| {
            let snapshot = Snapshot {
                name: "illustration fixture.png",
                status: "Descargando",
                received: 1_000_000,
                units: ByteUnits::Si,
                connections,
                lanes: (show_details && visible_lane_count(connections).is_some())
                    .then_some([None; MAX_CONNECTIONS]),
                total: Some(2_000_000),
                checkpoint: None,
                speed: Some(500_000),
                remaining: Some(Duration::from_secs(2)),
                diagnostic: None,
                diagnostic_is_warning: false,
                mode: Mode::Receiving,
                show_details,
                can_pause: true,
                can_resume: false,
                can_change_link: false,
                can_cancel: true,
                show_redownload: false,
                can_redownload: false,
            };
            let mut element = view(snapshot, Language::Spanish, colors);
            let widget = element.as_widget_mut();
            widget.layout(
                &mut Tree::new(&*widget),
                &renderer,
                &layout::Limits::new(Size::ZERO, size),
            )
        };
        let roomy = Size::new(1110.0, 720.0);
        let compact = layout(roomy, false, 1);
        let single = layout(roomy, true, 1);
        let parallel = layout(roomy, true, MAX_CONNECTIONS as u8);
        fn inner(node: &layout::Node) -> &layout::Node {
            &node.children()[0].children()[0]
        }
        for (label, node) in [
            ("compact", &compact),
            ("single", &single),
            ("parallel", &parallel),
        ] {
            let viewport = &node.children()[0].children()[0];
            let body = &viewport.children()[0];
            assert_eq!(
                viewport.size().height,
                body.size().height,
                "{label}: normal windows fit without outer scrolling (body children {:?})",
                body.children()
                    .iter()
                    .map(|node| node.size().height)
                    .collect::<Vec<_>>()
            );
            let footer = body.children().last().unwrap();
            assert!(footer.bounds().y + footer.size().height <= viewport.size().height);
        }
        assert!(inner(&compact).size().height < inner(&single).size().height);
        assert!(inner(&single).size().height < inner(&parallel).size().height);
        let form = &inner(&parallel).children()[0].children()[0];
        let details = form.children().last().unwrap();
        let lanes = details.children().last().unwrap();
        let lane_scroll = lanes.children().last().unwrap();
        assert_eq!(
            lane_scroll.size().height,
            lane_viewport_height(MAX_CONNECTIONS)
        );
        assert_eq!(lane_scroll.children()[0].children().len(), MAX_CONNECTIONS);

        let tiny = layout(Size::new(540.0, 300.0), true, 1);
        assert!(inner(&tiny).size().height < inner(&tiny).children()[0].size().height);
    }
}
