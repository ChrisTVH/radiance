mod lanes;
mod track;

use lanes::{connection_count, lanes_view, visible_lane_count};
use track::{Amounts, Track};

use crate::{
    app::Message,
    color,
    ui::components::hatched_rule,
    ui::interaction::{Role, Semantic, control},
    ui::style::control_border,
    ui::telemetry::LaneSample,
    ui::views::{HEADING, control_style, flat_scrollbar},
};
use iced::{
    Alignment, Color, Element, Length, Pixels,
    widget::{Button, Space, button, column, container, responsive, row, rule, scrollable, text},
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

#[derive(Clone)]
pub(crate) struct Snapshot<'a> {
    pub name: &'a str,
    pub status: &'a str,
    pub received: u64,
    pub units: ByteUnits,
    pub connections: u8,
    pub lanes: Option<[Option<LaneSample>; MAX_CONNECTIONS]>,
    pub total: Option<u64>,
    pub checkpoint: Option<u64>,
    pub segmented: bool,
    pub speed: Option<u64>,
    pub remaining: Option<Duration>,
    pub diagnostic: Option<String>,
    pub diagnostic_is_warning: bool,
    pub mode: Mode,
    pub show_details: bool,
    pub can_pause: bool,
    pub cancel_only: bool,
    pub can_resume: bool,
    pub can_change_link: bool,
    pub can_cancel: bool,
    pub show_redownload: bool,
    pub can_redownload: bool,
    pub show_location: bool,
    pub can_location: bool,
    pub location_feedback: Option<&'a str>,
}

pub(crate) fn view<'a>(
    snapshot: Snapshot<'a>,
    language: Language,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |size| {
        // Iced supplies logical dimensions at the active text scale.
        progress_dialog(
            snapshot.clone(),
            language.clone(),
            colors,
            size.width < 560.0 || size.height < 400.0,
        )
    })
    .into()
}

fn progress_dialog<'a>(
    snapshot: Snapshot<'a>,
    language: Language,
    colors: Colors,
    compact: bool,
) -> Element<'a, Message> {
    let catalog = language.catalog();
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
        || catalog.dialog_progress_unknown_size.to_string(),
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

    let name = if compact {
        super::marquee::ellipsized_label(snapshot.name, 19.0, 25.0, None)
    } else {
        text(snapshot.name)
            .size(19)
            .line_height(Pixels(25.0))
            .wrapping(text::Wrapping::WordOrGlyph)
            .into()
    };
    let mut track_semantic = Semantic::new(
        "progress.track",
        Role::ProgressBar,
        catalog.dialog_progress_download_progress.as_ref(),
    );
    track_semantic.numeric_percent = amounts.percent().map(f64::from);
    let mut form = column![
        text(catalog.dialog_progress_download_progress.clone())
            .font(HEADING)
            .size(28)
            .line_height(Pixels(34.0)),
        hatched_rule(colors),
        name,
        row![
            text(snapshot.status)
                .size(14)
                .line_height(Pixels(23.0))
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .color(color(status_color)),
            text(percent)
                .size(14)
                .line_height(Pixels(23.0))
                .color(color(colors.muted)),
        ]
        .align_y(Alignment::Center)
        .spacing(12),
        crate::ui::interaction::describe(Element::new(Track { amounts, colors }), track_semantic),
        row![
            stat(
                catalog.dialog_progress_file_size.clone(),
                bytes(snapshot.total),
                colors
            ),
            stat(
                catalog.dialog_progress_downloaded.clone(),
                bytes(Some(snapshot.received)),
                colors
            ),
        ]
        .spacing(12),
        row![
            stat(
                catalog.dialog_progress_transfer_speed.clone(),
                speed,
                colors
            ),
            stat(
                catalog.dialog_progress_time_remaining.clone(),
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

    if let Some(feedback) = snapshot.location_feedback {
        form = form.push(text(feedback).size(13).color(color(colors.muted)));
    }
    form = form.push(rule::horizontal(1).style(move |theme| rule::Style {
        color: color(colors.rule),
        snap: true,
        ..rule::default(theme)
    }));
    if snapshot.show_details {
        let downloaded = if snapshot.mode == Mode::Completed {
            catalog.dialog_progress_saved.clone()
        } else {
            catalog.dialog_progress_transferred.clone()
        };
        let legend = row![
            key(
                if amounts.has_checkpoint() {
                    catalog.dialog_progress_saved_for_resuming.clone()
                } else {
                    downloaded
                },
                colors.bar,
                colors
            ),
            key(
                catalog.dialog_progress_not_yet_saved.clone(),
                colors.warning,
                colors
            ),
            key(
                catalog.dialog_progress_left_to_download.clone(),
                colors.rule,
                colors
            ),
        ]
        .spacing(9);
        let details = match (snapshot.mode, snapshot.checkpoint) {
            (Mode::Completed, _) => catalog.dialog_progress_file_saved.to_string(),
            (_, Some(checkpoint)) => radiance_desktop::i18n::render(
                catalog.dialog_progress_checkpoint_amount.as_ref(),
                &[(
                    "bytes",
                    &language.format_byte_size(checkpoint.min(snapshot.received), snapshot.units),
                )],
            ),
            (_, None) => catalog
                .dialog_progress_no_verified_resume_checkpoint
                .to_string(),
        };
        let mut detail_content = column![
            text(catalog.dialog_progress_transfer_details.clone())
                .font(HEADING)
                .size(18),
            row![
                text(catalog.dialog_progress_transfer.clone())
                    .size(12)
                    .color(color(colors.muted)),
                text(connection_count(&language, snapshot.connections)).size(15),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .wrap(),
            legend.wrap(),
            text(details).size(13).color(color(colors.muted)),
        ]
        .spacing(8);
        if snapshot.segmented {
            detail_content = detail_content.push(
                text(catalog.ui_transfer_parts.clone())
                    .size(12)
                    .color(color(colors.muted)),
            );
        }
        if amounts.has_checkpoint() && !snapshot.segmented {
            let cadence = language.format_byte_size(CHECKPOINT_BYTES, snapshot.units);
            detail_content = detail_content.push(
                text(radiance_desktop::i18n::render(
                    catalog.dialog_progress_checkpoint_cadence.as_ref(),
                    &[("cadence", &cadence)],
                ))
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
                &language,
                snapshot.units,
                colors,
                compact,
            ));
        }
        form = form.push(detail_content);
    }
    let details_label = if snapshot.show_details {
        catalog.dialog_progress_hide_details.clone()
    } else {
        catalog.dialog_progress_show_details.clone()
    };
    let mut actions = row![control(
        progress_button(details_label.clone(), colors, 148.0, compact),
        Some(Message::ToggleProgressDetails),
        Semantic::new("progress.details", Role::Button, details_label.as_ref())
            .expanded(snapshot.show_details),
        colors
    ),]
    .spacing(5)
    .align_y(Alignment::Center);
    let action_width = 118.0;
    if snapshot.can_pause || snapshot.can_resume {
        let (title, message) = if snapshot.can_pause {
            (
                if snapshot.cancel_only {
                    catalog.close.clone()
                } else {
                    catalog.pause.clone()
                },
                Message::Pause,
            )
        } else {
            (catalog.resume.clone(), Message::Resume)
        };
        actions = actions.push(control(
            progress_button(title.clone(), colors, action_width, compact),
            Some(message),
            Semantic::new("progress.transfer", Role::Button, title.as_ref()),
            colors,
        ));
    }
    if snapshot.show_location {
        actions = actions.push(control(
            progress_button(
                catalog.open_download_location.clone(),
                colors,
                165.0,
                compact,
            ),
            snapshot
                .can_location
                .then_some(Message::OpenDownloadLocation),
            Semantic::new(
                "progress.location",
                Role::Button,
                catalog.open_download_location.as_ref(),
            ),
            colors,
        ));
    }
    if snapshot.show_redownload {
        actions = actions.push(control(
            progress_button(catalog.redownload_missing.clone(), colors, 165.0, compact),
            snapshot
                .can_redownload
                .then_some(Message::RedownloadMissing),
            Semantic::new(
                "progress.redownload",
                Role::Button,
                catalog.redownload_missing.as_ref(),
            ),
            colors,
        ));
    }
    if snapshot.can_change_link {
        actions = actions.push(control(
            progress_button(
                catalog.dialog_progress_change_link.clone(),
                colors,
                action_width,
                compact,
            ),
            Some(Message::OfferReplacement),
            Semantic::new(
                "progress.replacement",
                Role::Button,
                catalog.dialog_progress_change_link.as_ref(),
            ),
            colors,
        ));
    }
    if snapshot.can_cancel {
        actions = actions.push(control(
            progress_button(
                catalog.dialog_manage_delete.clone(),
                colors,
                action_width,
                compact,
            ),
            Some(Message::ShowDelete),
            Semantic::new(
                "progress.delete",
                Role::Button,
                catalog.dialog_manage_delete.as_ref(),
            ),
            colors,
        ));
    }
    actions = actions.push(control(
        progress_button(catalog.dismiss.clone(), colors, action_width, compact),
        Some(Message::CloseAdd),
        Semantic::new("progress.close", Role::Button, catalog.dismiss.as_ref()),
        colors,
    ));
    let footer = actions.width(Length::Fill).wrap().align_x(Alignment::End);
    progress_modal(
        form.into(),
        footer.into(),
        colors,
        compact,
        catalog.dialog_progress_download_progress.as_ref(),
    )
}

fn progress_button(
    title: std::borrow::Cow<'static, str>,
    colors: Colors,
    width: f32,
    compact: bool,
) -> Button<'static, Message> {
    if compact {
        button(
            text(title)
                .size(15)
                .line_height(Pixels(20.0))
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([6, 8])
        .style(move |_, status| control_style(colors, status, false))
    } else {
        super::dialog_button(title, colors).width(width)
    }
}

fn progress_modal<'a>(
    form: Element<'a, Message>,
    footer: Element<'a, Message>,
    colors: Colors,
    compact: bool,
    title: &str,
) -> Element<'a, Message> {
    let body: Element<'_, Message> = if compact {
        // The footer measures first; only the report takes the remaining
        // height. Even with expanded details, closing never requires a scroll.
        column![
            scrollable(form)
                .height(Length::Fill)
                .style(flat_scrollbar(colors)),
            footer,
        ]
        .spacing(7)
        .into()
    } else {
        // Remain naturally sized, with no scrollbar while the form fits.
        scrollable(column![form, footer].spacing(11))
            .height(Length::Shrink)
            .style(flat_scrollbar(colors))
            .into()
    };
    let panel = container(body)
        .padding(if compact { 12 } else { 22 })
        .width(Length::Fill)
        .max_width(680)
        .style(move |_| container::Style {
            background: Some(color(colors.panel).into()),
            border: control_border(color(colors.rule), 1.0),
            snap: true,
            ..container::Style::default()
        });
    container(super::modal::dialog_panel(
        panel,
        ("dialog.progress", title),
    ))
    .center(Length::Fill)
    .padding(if compact { 10 } else { 16 })
    .style(|_| container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.52)))
    .into()
}

fn stat(
    label: std::borrow::Cow<'static, str>,
    value: String,
    colors: Colors,
) -> Element<'static, Message> {
    column![
        text(label).size(12).color(color(colors.muted)),
        text(value)
            .size(17)
            .line_height(Pixels(23.0))
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(2)
    .width(Length::FillPortion(1))
    .into()
}

fn key(
    label: std::borrow::Cow<'static, str>,
    swatch: [u8; 3],
    colors: Colors,
) -> Element<'static, Message> {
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
        use iced::{
            Event, Font, Rectangle,
            advanced::{Layout, Shell, clipboard, mouse, renderer::Headless},
            futures::FutureExt,
        };

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer must initialize without a display");
        let colors = *radiance_desktop::theme::Appearance::Dark.colors();
        let snapshot = |show_details, connections| Snapshot {
            name: "illustration fixture.png",
            status: "Descargando",
            received: 1_000_000,
            units: ByteUnits::Si,
            connections,
            lanes: (show_details && visible_lane_count(connections).is_some())
                .then_some([None; MAX_CONNECTIONS]),
            total: Some(2_000_000),
            checkpoint: None,
            segmented: false,
            speed: Some(500_000),
            remaining: Some(Duration::from_secs(2)),
            diagnostic: None,
            diagnostic_is_warning: false,
            mode: Mode::Receiving,
            show_details,
            can_pause: true,
            cancel_only: false,
            can_resume: false,
            can_change_link: false,
            can_cancel: true,
            show_redownload: false,
            can_redownload: false,
            show_location: false,
            can_location: false,
            location_feedback: None,
        };
        let layout = |size: Size, show_details, connections| {
            let mut element = view(
                snapshot(show_details, connections),
                Language::Spanish,
                colors,
            );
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
            &node.children()[0].children()[0].children()[0]
        }
        for (label, node) in [
            ("compact", &compact),
            ("single", &single),
            ("parallel", &parallel),
        ] {
            let viewport = inner(node);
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

        for size in [Size::new(330.0, 220.0), Size::new(555.0, 360.0)] {
            let mut element = view(
                snapshot(true, MAX_CONNECTIONS as u8),
                Language::Spanish,
                colors,
            );
            let widget = element.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let tiny = widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
            let body = inner(&tiny);
            let viewport = &body.children()[0];
            let footer = &body.children()[1];
            assert!(viewport.size().height > 40.0);
            assert!(viewport.size().height < viewport.children()[0].size().height);
            assert!(footer.bounds().y + footer.size().height <= body.size().height);
            assert_eq!(footer.children().len(), 4);
            assert!(footer.children().iter().all(|button| {
                button.size().height >= 30.0
                    && button.bounds().x + button.size().width <= body.size().width
            }));

            let root = Layout::new(&tiny);
            let mut parts = root
                .children()
                .next()
                .unwrap()
                .children()
                .next()
                .unwrap()
                .children()
                .next()
                .unwrap()
                .children();
            let report = parts.next().unwrap().bounds();
            let close = parts.next().unwrap().children().last().unwrap().bounds();
            let visible = Rectangle::with_size(size);
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            widget.update(
                &mut tree,
                &Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -120.0 },
                }),
                root,
                mouse::Cursor::Available(report.center()),
                &renderer,
                &mut clipboard::Null,
                &mut shell,
                &visible,
            );
            assert!(shell.is_event_captured());
            assert!(
                shell.is_empty(),
                "scrolling the report should stay widget-local"
            );
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                widget.update(
                    &mut tree,
                    &Event::Mouse(event),
                    root,
                    mouse::Cursor::Available(close.center()),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &visible,
                );
            }
            assert!(matches!(messages.as_slice(), [Message::CloseAdd]));
        }
    }
}
