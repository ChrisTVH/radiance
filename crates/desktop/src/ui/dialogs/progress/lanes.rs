use super::{Mode, track::LaneTrack};
use crate::{
    app::Message,
    color,
    ui::{
        telemetry::LaneSample,
        views::{HEADING, flat_scrollbar},
    },
};
use iced::{
    Color, Element, Length, Pixels,
    widget::{column, container, row, rule, scrollable, text},
};
use radiance_desktop::{
    ConnectionPhase, ConnectionProgress, MAX_CONNECTIONS,
    i18n::{ByteUnits, Language},
    theme::Colors,
};

pub(super) fn connection_count(language: &Language, count: u8) -> String {
    match count {
        0 => "—".to_owned(),
        1 => language.catalog().dialog_progress_single_stream.to_string(),
        count => radiance_desktop::i18n::render(
            language.catalog().dialog_progress_connection_count.as_ref(),
            &[("count", &language.format_number(u64::from(count)))],
        ),
    }
}

pub(super) fn visible_lane_count(capacity: u8) -> Option<usize> {
    let count = usize::from(capacity);
    (2..=MAX_CONNECTIONS).contains(&count).then_some(count)
}

const LANE_ROW_HEIGHT: f32 = 20.0;
const LANE_ROW_GAP: f32 = 6.0;
const VISIBLE_LANE_ROWS: usize = 4;

pub(super) fn lane_viewport_height(count: usize) -> f32 {
    let visible = count.min(VISIBLE_LANE_ROWS);
    LANE_ROW_HEIGHT * visible as f32 + LANE_ROW_GAP * visible.saturating_sub(1) as f32
}

pub(super) fn lanes_view(
    lanes: [Option<LaneSample>; MAX_CONNECTIONS],
    count: usize,
    mode: Mode,
    language: &Language,
    units: ByteUnits,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let catalog = language.catalog();
    let mut content = column![
        text(catalog.dialog_progress_progress_per_connection.clone())
            .font(HEADING)
            .size(17),
        Element::new(LaneTrack {
            lanes,
            count,
            colors
        }),
    ]
    .spacing(6);
    if !compact {
        content = content.push(lane_row(
            [
                catalog.dialog_progress_connection.to_string(),
                catalog.dialog_progress_byte_range.to_string(),
                catalog.dialog_progress_received.to_string(),
                catalog.dialog_progress_status.to_string(),
            ],
            None,
            colors,
        ));
    }
    content = content.push(rule::horizontal(1).style(move |theme| rule::Style {
        color: color(colors.rule),
        snap: true,
        ..rule::default(theme)
    }));
    let mut rows = column![].spacing(LANE_ROW_GAP);
    for (index, sample) in lanes.into_iter().take(count).enumerate() {
        let (range, received, phase, status_color) = match sample {
            Some(sample) => {
                let lane = sample.progress;
                let (phase, ink) = if sample.previous_attempt {
                    (
                        catalog.dialog_progress_last_sample.clone(),
                        color(colors.muted),
                    )
                } else {
                    lane_phase(lane.phase, mode, language, colors)
                };
                (
                    lane_range(&lane, language),
                    language.format_byte_size(lane.received, units),
                    phase,
                    ink,
                )
            }
            None => (
                "—".to_owned(),
                "—".to_owned(),
                catalog.dialog_progress_no_sample.clone(),
                color(colors.muted),
            ),
        };
        let index = format!("#{}", language.format_number(index as u64 + 1));
        rows = if compact {
            rows.push(
                column![
                    row![
                        text(index).size(13),
                        text(phase).size(13).color(status_color),
                    ]
                    .spacing(6),
                    text(radiance_desktop::i18n::render(
                        catalog.dialog_progress_received_label.as_ref(),
                        &[("received", &received)]
                    ))
                    .size(13)
                    .wrapping(text::Wrapping::WordOrGlyph),
                    text(radiance_desktop::i18n::render(
                        catalog.dialog_progress_range_label.as_ref(),
                        &[("range", &range)]
                    ))
                    .size(12)
                    .color(color(colors.muted))
                    .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(1),
            )
        } else {
            rows.push(lane_row(
                [index, range, received, phase.to_string()],
                Some(status_color),
                colors,
            ))
        };
    }
    // In compact mode the form already scrolls; avoid a nested viewport.
    content = if !compact && count > VISIBLE_LANE_ROWS {
        content.push(
            scrollable(rows)
                .height(lane_viewport_height(count))
                .style(flat_scrollbar(colors)),
        )
    } else {
        content.push(rows)
    };
    content.into()
}

fn lane_row(
    [index, range, received, status]: [String; 4],
    status_color: Option<Color>,
    colors: Colors,
) -> Element<'static, Message> {
    let base = if status_color.is_some() {
        color(colors.text)
    } else {
        color(colors.muted)
    };
    let cell = |value, weight, ink| {
        container(
            text(value)
                .size(13)
                .line_height(Pixels(18.0))
                .wrapping(text::Wrapping::None)
                .color(ink),
        )
        .clip(true)
        .height(LANE_ROW_HEIGHT)
        .width(Length::FillPortion(weight))
    };
    row![
        cell(index, 2, base),
        cell(range, 5, base),
        cell(received, 2, base),
        cell(status, 4, status_color.unwrap_or(base)),
    ]
    .spacing(9)
    .into()
}

fn lane_range(lane: &ConnectionProgress, language: &Language) -> String {
    if lane.end <= lane.start {
        return "—".to_owned();
    }
    // The table shows inclusive byte offsets. HTTP ranges use the same convention.
    format!(
        "{}–{}",
        language.format_number(lane.start),
        language.format_number(lane.end - 1),
    )
}

fn lane_phase(
    phase: ConnectionPhase,
    mode: Mode,
    language: &Language,
    colors: Colors,
) -> (std::borrow::Cow<'static, str>, Color) {
    let catalog = language.catalog();
    match phase {
        ConnectionPhase::Receiving if mode == Mode::Receiving => (
            catalog.dialog_progress_receiving.clone(),
            color(colors.action),
        ),
        ConnectionPhase::Receiving => (
            catalog.dialog_progress_inactive.clone(),
            color(colors.muted),
        ),
        ConnectionPhase::Buffered => (
            catalog.dialog_progress_not_yet_saved.clone(),
            color(colors.warning),
        ),
        ConnectionPhase::Saved => (catalog.dialog_progress_saved.clone(), color(colors.action)),
        ConnectionPhase::Failed => (catalog.dialog_progress_failed.clone(), color(colors.error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localizes_only_the_reported_number_of_connections() {
        assert_eq!(connection_count(&Language::Spanish, 0), "—");
        assert_eq!(connection_count(&Language::Spanish, 1), "Flujo único");
        assert_eq!(
            connection_count(&Language::Spanish, 4),
            "4 conexiones en paralelo"
        );
        assert_eq!(
            connection_count(&Language::English, 2),
            "2 parallel connections"
        );
    }

    #[test]
    fn only_confirmed_parallel_capacity_has_a_table_and_large_pools_are_scrollable() {
        assert_eq!(visible_lane_count(0), None);
        assert_eq!(visible_lane_count(1), None);
        for count in [2, 3, 4, 5, 6] {
            assert_eq!(visible_lane_count(count), Some(usize::from(count)));
        }
        assert_eq!(
            visible_lane_count(MAX_CONNECTIONS as u8),
            Some(MAX_CONNECTIONS)
        );
        assert_eq!(visible_lane_count(MAX_CONNECTIONS as u8 + 1), None);
        assert_eq!(lane_viewport_height(2), 46.0);
        assert_eq!(
            lane_viewport_height(8),
            lane_viewport_height(MAX_CONNECTIONS)
        );
        assert!(lane_viewport_height(MAX_CONNECTIONS) < 160.0);
    }

    #[test]
    fn byte_ranges_use_inclusive_end_and_inactive_lanes_do_not_claim_receiving() {
        let colors = *radiance_desktop::theme::Appearance::Dark.colors();
        let lane = ConnectionProgress {
            index: 1,
            start: 1_003,
            end: 2_001,
            received: 4,
            phase: ConnectionPhase::Receiving,
        };
        assert_eq!(lane_range(&lane, &Language::Spanish), "1.003–2.000");
        let malformed = ConnectionProgress {
            end: lane.start,
            ..lane
        };
        assert_eq!(lane_range(&malformed, &Language::Spanish), "—");
        for mode in [Mode::Waiting, Mode::Stopped, Mode::Completed] {
            assert_eq!(
                lane_phase(lane.phase, mode, &Language::Spanish, colors).0,
                "Sin actividad",
            );
        }
        assert_eq!(
            lane_phase(lane.phase, Mode::Receiving, &Language::Spanish, colors).0,
            "Recibiendo"
        );
    }
}
