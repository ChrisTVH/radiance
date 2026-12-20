use super::{Mode, Snapshot};
use crate::{app::Message, color, ui::telemetry::LaneSample};
use iced::{
    Color, Degrees, Length, Rectangle, Renderer, Size, Theme,
    advanced::{Layout, Renderer as _, Widget, layout, mouse, renderer, widget::Tree},
    gradient,
};
use radiance_desktop::{ConnectionPhase, MAX_CONNECTIONS, theme::Colors};

#[derive(Clone, Copy)]
pub(super) struct Amounts {
    received: u64,
    total: Option<u64>,
    checkpoint: Option<u64>,
    complete: bool,
}

impl From<&Snapshot<'_>> for Amounts {
    fn from(snapshot: &Snapshot<'_>) -> Self {
        Self {
            received: snapshot.received,
            total: snapshot.total,
            checkpoint: snapshot.checkpoint,
            complete: snapshot.mode == Mode::Completed,
        }
    }
}

impl Amounts {
    pub(super) fn has_checkpoint(self) -> bool {
        self.checkpoint.is_some() && !self.complete
    }

    // Integer arithmetic keeps the durable boundary inside the received extent at every width.
    fn width_for(bytes: u64, total: u64, width: u32) -> u32 {
        if total == 0 {
            return 0;
        }
        ((u128::from(bytes.min(total)) * u128::from(width)) / u128::from(total)) as u32
    }

    fn bands(self, width: u32) -> (u32, u32) {
        if self.complete {
            return (width, width);
        }
        let Some(total) = self.total else {
            return (0, 0);
        };
        let received = Self::width_for(self.received, total, width);
        let checkpoint = self.checkpoint.map_or(received, |bytes| {
            Self::width_for(bytes.min(self.received), total, width)
        });
        (checkpoint, received)
    }

    pub(super) fn percent(self) -> Option<u32> {
        if self.complete {
            return Some(100);
        }
        self.total
            .map(|total| Self::width_for(self.received, total, 100))
    }
}

const TRACK_HEIGHT: u32 = 18;
const STRIPE_PERIOD: u32 = 12;

pub(super) struct Track {
    pub(super) amounts: Amounts,
    pub(super) colors: Colors,
}

impl Widget<Message, Theme, Renderer> for Track {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(TRACK_HEIGHT as f32))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(TRACK_HEIGHT as f32))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let width = bounds.width.floor() as u32;
        let (checkpoint, received) = self.amounts.bands(width);
        paint_track(renderer, bounds, *viewport, |brush| {
            brush.backdrop(0, width, color(self.colors.rule));
            brush.band(0, checkpoint, color(self.colors.bar));
            brush.band(checkpoint, received, color(self.colors.warning));
        });
    }
}

const LANE_HEIGHT: u32 = 14;

pub(super) struct LaneTrack {
    pub(super) lanes: [Option<LaneSample>; MAX_CONNECTIONS],
    pub(super) count: usize,
    pub(super) colors: Colors,
}

impl Widget<Message, Theme, Renderer> for LaneTrack {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(LANE_HEIGHT as f32))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(LANE_HEIGHT as f32))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let width = bounds.width.floor() as u32;
        paint_track(renderer, bounds, *viewport, |brush| {
            for (i, sample) in self.lanes.iter().take(self.count).enumerate() {
                let Some((start, end)) = lane_bounds(width, self.count, i) else {
                    continue;
                };
                brush.backdrop(start, end, color(self.colors.rule));
                let Some(sample) = sample else { continue };
                let lane = sample.progress;
                let received = Amounts::width_for(
                    lane.received,
                    lane.end.saturating_sub(lane.start),
                    end - start,
                );
                let ink = if sample.previous_attempt {
                    self.colors.muted
                } else {
                    match lane.phase {
                        ConnectionPhase::Saved => self.colors.bar,
                        ConnectionPhase::Receiving | ConnectionPhase::Buffered => {
                            self.colors.warning
                        }
                        ConnectionPhase::Failed => self.colors.error,
                    }
                };
                brush.band(start, start + received, color(ink));
            }
        });
    }
}

fn lane_bounds(width: u32, count: usize, index: usize) -> Option<(u32, u32)> {
    if index >= count {
        return None;
    }
    // Equal slots, with a narrow gap only when room remains for every lane.
    // Use a cumulative division so the last slot reaches the exact right edge.
    let gap = (u128::from(width) / count as u128).saturating_sub(1).min(3);
    let span = u128::from(width) - gap * (count - 1) as u128;
    let edge = |i: usize| (span * i as u128 / count as u128 + gap * index as u128) as u32;
    Some((edge(index), edge(index + 1)))
}

fn paint_track(
    renderer: &mut Renderer,
    bounds: Rectangle,
    viewport: Rectangle,
    paint: impl FnOnce(&mut TrackBrush<'_>),
) {
    if let Some(visible) = bounds.intersection(&viewport) {
        paint(&mut TrackBrush {
            renderer,
            bounds,
            visible,
        });
    }
}

struct TrackBrush<'a> {
    renderer: &'a mut Renderer,
    bounds: Rectangle,
    visible: Rectangle,
}

impl TrackBrush<'_> {
    fn backdrop(&mut self, start: u32, end: u32, ink: Color) {
        if start < end {
            self.quad(start, 0, end - start, self.bounds.height.floor(), ink);
        }
    }

    fn band(&mut self, start: u32, end: u32, ink: Color) {
        if start >= end {
            return;
        }
        self.backdrop(start, end, ink);
        let height = self.bounds.height.floor() as u32;
        let band = Rectangle {
            x: self.bounds.x + start as f32,
            y: self.bounds.y,
            width: (end - start) as f32,
            height: height as f32,
        };
        let Some(clip) = band.intersection(&self.visible) else {
            return;
        };
        if height == 0 {
            return;
        }

        // Each motif normally needs one shader quad. Adjust its phase after
        // clipping rather than creating a full-window clip mask per band.
        let track_x = self.bounds.x;
        let track_y = self.bounds.y;
        for stripe in stripe_origins(start, end, height) {
            let tile = Rectangle {
                x: track_x + stripe as f32 - height as f32 - 1.0,
                y: track_y,
                width: height as f32 + 7.0,
                height: height as f32,
            };
            let Some(bounds) = tile.intersection(&clip) else {
                continue;
            };
            let span = bounds.width.max(bounds.height);
            let center = bounds.center();
            let projected_center = (center.x - track_x) + (center.y - track_y);
            let seam = 0.5 + (stripe as f32 + 2.5 - projected_center) / span;
            if let Some(gradient) = stripe_gradient(span, seam, ink) {
                self.renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        snap: true,
                        ..renderer::Quad::default()
                    },
                    iced::Gradient::Linear(gradient),
                );
            } else {
                // An extremely short edge can put a color stop outside the
                // usable projection. Only that clipped motif uses scanlines.
                for y in 0..height {
                    let x = stripe - i64::from(y) - 1;
                    for (from, tone) in [(x, Tone::Highlight), (x + 3, Tone::Shadow)] {
                        let left = from.max(i64::from(start));
                        let right = (from + 3).min(i64::from(end));
                        if left < right {
                            self.quad(left as u32, y, (right - left) as u32, 1.0, tones(ink, tone));
                        }
                    }
                }
            }
        }
    }

    fn quad(&mut self, x: u32, y: u32, w: u32, h: f32, tone: Color) {
        if w == 0 || h == 0.0 {
            return;
        }
        let section = Rectangle {
            x: self.bounds.x + x as f32,
            y: self.bounds.y + y as f32,
            width: w as f32,
            height: h,
        };
        if let Some(bounds) = section.intersection(&self.visible) {
            self.renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    snap: true,
                    ..renderer::Quad::default()
                },
                tone,
            );
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
    Highlight,
    Shadow,
}

fn tones(base: Color, tone: Tone) -> Color {
    // Mix toward white and black rather than adjacent palette colors, whose
    // brightness can be nearly identical. The band keeps its blue/amber hue.
    let (target, amount) = match tone {
        Tone::Highlight => (1.0, 0.62),
        Tone::Shadow => (0.0, 0.43),
    };
    let mix = |channel| channel + (target - channel) * amount;
    Color::from_rgb(mix(base.r), mix(base.g), mix(base.b))
}

fn stripe_origins(start: u32, end: u32, height: u32) -> impl Iterator<Item = i64> {
    let period = i64::from(STRIPE_PERIOD);
    let start = i64::from(start);
    let first = start - start.rem_euclid(period);
    (first..i64::from(end) + i64::from(height)).step_by(STRIPE_PERIOD as usize)
}

fn stripe_gradient(span: f32, seam: f32, ink: Color) -> Option<gradient::Linear> {
    // At 135° the stops are positioned in the x+y coordinate. The
    // gradients interpolate only across the sub-pixel transition edges.
    let inset = 3.0 / span;
    let edge = 0.04 / span;
    if seam - inset - edge < 0.0 || seam + inset + edge > 1.0 {
        return None;
    }
    let light = tones(ink, Tone::Highlight);
    let dark = tones(ink, Tone::Shadow);
    let clear_light = Color { a: 0.0, ..light };
    let clear_dark = Color { a: 0.0, ..dark };
    Some(
        gradient::Linear::new(Degrees(135.0))
            .add_stop(seam - inset - edge, clear_light)
            .add_stop(seam - inset + edge, light)
            .add_stop(seam - edge, light)
            .add_stop(seam + edge, dark)
            .add_stop(seam + inset - edge, dark)
            .add_stop(seam + inset + edge, clear_dark),
    )
}

// Pixel reference for the rendering tests.
#[cfg(test)]
fn stripe_runs(start: u32, end: u32, row: u32) -> impl Iterator<Item = (u32, u32, Tone)> {
    let (start, end) = (i64::from(start), i64::from(end));
    let period = i64::from(STRIPE_PERIOD);
    let phase = period - 1 - i64::from(row % STRIPE_PERIOD);
    // The first diagonal may begin before x = 0. Clip it after placing it,
    // just like the last diagonal, so the pattern has no blank leading block.
    let first = start - (start - phase).rem_euclid(period);
    (first..end)
        .step_by(STRIPE_PERIOD as usize)
        .flat_map(|x| [(x, 3, Tone::Highlight), (x + 3, 3, Tone::Shadow)])
        .filter_map(move |(x, width, tone)| {
            let from = x.max(start);
            let to = (x + width).min(end);
            (from < to).then(|| (from as u32, (to - from) as u32, tone))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Pixels;

    fn amounts(received: u64, total: Option<u64>, checkpoint: Option<u64>) -> Amounts {
        Amounts {
            received,
            total,
            checkpoint,
            complete: false,
        }
    }

    #[test]
    fn progress_bands_avoid_overflow_and_clip_to_received() {
        assert_eq!(
            amounts(u64::MAX - 1, Some(u64::MAX), Some(u64::MAX / 2)).bands(100),
            (49, 99)
        );
        assert_eq!(amounts(22, Some(10), Some(22)).bands(60), (60, 60));
        assert_eq!(amounts(3, Some(10), Some(9)).bands(60), (18, 18));
        assert_eq!(amounts(3, Some(10), None).bands(60), (18, 18));
        assert_eq!(amounts(3, Some(10), Some(0)).bands(60), (0, 18));
        assert_eq!(amounts(4, Some(10), Some(2)).bands(0), (0, 0));
    }

    #[test]
    fn unknown_length_never_guesses_and_complete_zero_byte_is_full() {
        assert_eq!(amounts(40, None, Some(20)).bands(100), (0, 0));
        assert_eq!(amounts(40, None, Some(20)).percent(), None);
        assert_eq!(amounts(0, Some(0), None).percent(), Some(0));
        let completed = Amounts {
            complete: true,
            ..amounts(0, Some(0), None)
        };
        assert_eq!(completed.bands(100), (100, 100));
        assert_eq!(completed.percent(), Some(100));
    }

    #[test]
    fn both_theme_bands_have_three_visibly_distinct_tones_at_twelve_percent() {
        use radiance_desktop::theme::Appearance;
        let brightness = |c: Color| c.r * 0.2126 + c.g * 0.7152 + c.b * 0.0722;
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = appearance.colors();
            for base in [color(colors.bar), color(colors.warning)] {
                assert!(brightness(tones(base, Tone::Highlight)) - brightness(base) > 0.14);
                assert!(brightness(base) - brightness(tones(base, Tone::Shadow)) > 0.14);
            }
        }
        let (checkpoint, received) = amounts(12, Some(100), Some(5)).bands(600);
        assert_eq!((checkpoint, received), (30, 72));
        for (start, end) in [(0, checkpoint), (checkpoint, received)] {
            let strokes = stripe_runs(start, end, 7).collect::<Vec<_>>();
            assert!(strokes.iter().any(|(_, _, tone)| *tone == Tone::Highlight));
            assert!(strokes.iter().any(|(_, _, tone)| *tone == Tone::Shadow));
            assert!(strokes.iter().all(|(x, w, _)| *x >= start && x + w <= end));
        }
    }

    #[test]
    fn diagonal_lanes_preserve_phase_and_clip_at_both_ends() {
        assert_eq!(
            stripe_runs(0, 12, 11).collect::<Vec<_>>(),
            [(0, 3, Tone::Highlight), (3, 3, Tone::Shadow)]
        );
        assert_eq!(
            stripe_runs(2, 4, 11).collect::<Vec<_>>(),
            [(2, 1, Tone::Highlight), (3, 1, Tone::Shadow)]
        );
        assert_eq!(
            stripe_runs(11, 13, 0).collect::<Vec<_>>(),
            [(11, 2, Tone::Highlight)]
        );
        assert_eq!(
            stripe_runs(0, 5, 12).collect::<Vec<_>>(),
            [(0, 2, Tone::Highlight), (2, 3, Tone::Shadow)]
        );
        assert_eq!(stripe_runs(8, 8, 4).count(), 0);
        assert_ne!(
            stripe_runs(0, 24, 10).collect::<Vec<_>>(),
            stripe_runs(0, 24, 11).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn diagonal_shader_matches_reference_pixels_across_colored_bands() {
        use iced::{Font, advanced::renderer::Headless, futures::FutureExt};
        use radiance_desktop::theme::Appearance;

        const TARGET: Size<u32> = Size::new(232, 40);
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let bounds = Rectangle {
            x: 11.0,
            y: 7.0,
            width: 197.0,
            height: TRACK_HEIGHT as f32,
        };
        // Crop a few pixels from both ends to exercise the shared clip as well.
        let visible = Rectangle {
            x: 14.0,
            y: 0.0,
            width: 190.0,
            height: 40.0,
        };
        let colors = Appearance::Dark.colors();
        let checkpoint = color(colors.bar);
        let fresh = color(colors.warning);
        let pending = color(colors.rule);
        let background = color(colors.background);
        renderer.reset(Rectangle::with_size(Size::new(
            TARGET.width as f32,
            TARGET.height as f32,
        )));
        paint_track(&mut renderer, bounds, visible, |brush| {
            brush.backdrop(0, 197, pending);
            brush.band(0, 113, checkpoint);
            brush.band(113, 176, fresh);
        });
        let rgba = renderer.screenshot(TARGET, 1.0, background);
        let mut mismatches = 0;
        for y in 0..TRACK_HEIGHT {
            for x in 0..197 {
                let cx = 11 + x;
                let expected = if !(14..204).contains(&cx) {
                    background
                } else if x >= 176 {
                    pending
                } else {
                    let base = if x < 113 { checkpoint } else { fresh };
                    match (x + y + 1) % STRIPE_PERIOD {
                        0..=2 => tones(base, Tone::Highlight),
                        3..=5 => tones(base, Tone::Shadow),
                        _ => base,
                    }
                }
                .into_rgba8();
                let offset = (((7 + y) * TARGET.width + cx) * 4) as usize;
                if rgba[offset..offset + 4]
                    .iter()
                    .zip(expected)
                    .any(|(a, b)| a.abs_diff(b) > 2)
                {
                    mismatches += 1;
                }
            }
        }
        assert_eq!(
            mismatches, 0,
            "gradient differs from the original stripe pattern"
        );
        assert!(stripe_origins(0, 636, TRACK_HEIGHT).count() < 60);
    }

    #[test]
    fn short_and_clipped_edges_follow_one_phase_without_overlap() {
        for start in [0, 2, 11, 12, 21, u32::MAX - 22] {
            for width in 0..=22 {
                for y in 0..TRACK_HEIGHT {
                    let end = start + width;
                    let mut actual = vec![None; width as usize];
                    for (x, count, tone) in stripe_runs(start, end, y) {
                        assert!(x >= start && count > 0 && x + count <= end);
                        for pixel in x..x + count {
                            assert!(actual[(pixel - start) as usize].replace(tone).is_none());
                        }
                    }
                    let expected = (start..end).map(|x| {
                        match (u64::from(x) + u64::from(y) + 1) % u64::from(STRIPE_PERIOD) {
                            0..=2 => Some(Tone::Highlight),
                            3..=5 => Some(Tone::Shadow),
                            _ => None,
                        }
                    });
                    assert!(
                        actual.into_iter().eq(expected),
                        "start={start}, width={width}, y={y}"
                    );
                }
            }
        }
    }

    #[test]
    fn lane_layout_uses_exact_width_for_four_and_eight_connections() {
        for count in [1, 2, 4, 8, 16, 24, MAX_CONNECTIONS] {
            for width in [0, 3, 8, 17, 601, u32::MAX] {
                let slots = (0..count)
                    .map(|index| lane_bounds(width, count, index).unwrap())
                    .collect::<Vec<_>>();
                assert_eq!(slots[0].0, 0);
                assert_eq!(slots.last().unwrap().1, width);
                assert!(slots.iter().all(|(start, end)| start <= end));
                assert!(
                    slots
                        .windows(2)
                        .all(|p| (p[0].1..=p[0].1.saturating_add(3)).contains(&p[1].0))
                );
                if width >= count as u32 {
                    assert!(slots.iter().all(|(start, end)| start < end));
                }
            }
        }
        assert_eq!(lane_bounds(300, 0, 0), None);
        assert_eq!(lane_bounds(300, 4, 4), None);
    }
}
