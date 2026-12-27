use super::{Event, server::State};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Color32F, ExportMem, ImportAll, Offscreen, Renderer,
            damage::OutputDamageTracker,
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            sync::SyncPoint,
        },
    },
    utils::{Physical, Point, Rectangle},
};
use std::io;

mod credits;
#[cfg(feature = "offscreen-gpu")]
pub(super) mod export;
mod metrics;
pub(super) use credits::FrameCredits;
use metrics::{Metrics, start};

pub(super) enum BackendKind {
    Software,
    #[cfg(feature = "offscreen-gpu")]
    Gpu,
}
pub(super) const MAX_EDGE: i32 = 8192;
pub(super) const MAX_PIXELS: i64 = 16_777_216;

pub(super) fn bounded_size((w, h): (i32, i32), limit: i32) -> bool {
    (1..=limit.min(MAX_EDGE)).contains(&w)
        && (1..=limit.min(MAX_EDGE)).contains(&h)
        && i64::from(w) * i64::from(h) <= MAX_PIXELS
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) struct Dimensions {
    pub logical: (i32, i32),
    pub physical: (i32, i32),
    pub scale: f64,
}
impl Dimensions {
    pub(super) fn new([w, h]: [u32; 2], scale: f32) -> Self {
        let (w, h) = (
            w.clamp(1, MAX_EDGE as u32) as f64,
            h.clamp(1, MAX_EDGE as u32) as f64,
        );
        let s = if scale.is_finite() {
            (scale as f64).clamp(0.5, 4.)
        } else {
            1.
        };
        let s = s
            .min(f64::from(MAX_EDGE) / w.max(h))
            .min((MAX_PIXELS as f64 / (w * h)).sqrt());
        Self {
            logical: (w as _, h as _),
            physical: ((w * s).floor().max(1.) as _, (h * s).floor().max(1.) as _),
            scale: s,
        }
    }
}
#[cfg_attr(not(feature = "offscreen-gpu"), allow(dead_code))]
pub(super) struct DrawPass<'a> {
    pub(super) sync: &'a SyncPoint,
    pub(super) damaged: bool,
    pub(super) reallocated: bool,
    pub(super) size: (i32, i32),
    pub(super) publication: Option<(u64, u64)>,
}
pub(super) struct Canvas<R, T> {
    image: T,
    pub(super) renderer: R,
    size: (i32, i32),
    damage: OutputDamageTracker,
    metrics: Option<Metrics>,
}

impl<R, T> Drop for Canvas<R, T> {
    fn drop(&mut self) {
        if let Some(metrics) = &self.metrics {
            metrics.report();
        }
    }
}
impl<R, T> Canvas<R, T>
where
    R: Renderer + ImportAll + ExportMem + Offscreen<T>,
    R::TextureId: Clone + 'static,
{
    pub(super) fn new(mut renderer: R, state: &State) -> io::Result<Self> {
        let size = state.dims.physical;
        if !bounded_size(size, MAX_EDGE) {
            return Err(io::Error::other("invalid compositor target size"));
        }
        let image = renderer
            .create_buffer(Fourcc::Abgr8888, size.into())
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            renderer,
            image,
            size,
            damage: OutputDamageTracker::from_output(&state.output),
            metrics: Metrics::enabled(),
        })
    }
    #[cfg(feature = "offscreen-gpu")]
    pub(super) fn validate_target(&mut self) -> io::Result<()> {
        // GLES renderbuffer allocation itself does not check framebuffer
        // completeness. Fail startup before the first client commits.
        self.renderer
            .bind(&mut self.image)
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(())
    }
    pub(super) fn invalidate(&mut self, state: &State) {
        self.damage = OutputDamageTracker::from_output(&state.output);
    }
    pub(super) fn draw(&mut self, state: &State) -> io::Result<()> {
        self.draw_with(state, |_, _, _| Ok(false))
    }
    /// Observe every actual draw, including those without an available
    /// publication credit. True means a GPU frame used the reserved identity;
    /// false preserves the ordinary RGBA branch with that same identity.
    pub(super) fn draw_with(
        &mut self,
        state: &State,
        publish: impl FnOnce(&mut R, &R::Framebuffer<'_>, DrawPass<'_>) -> io::Result<bool>,
    ) -> io::Result<()> {
        // Match Linux's monotonic clock for Wayland frame timestamps. Use
        // a single sample for every toplevel, popup and subsurface in this
        // render cycle, rather than time since the helper was started.
        let frame_time: std::time::Duration = state.clock.now().into();
        let render_start = start(&self.metrics);
        let size = state.dims.physical;
        let reallocated = self.size != size;
        if reallocated {
            self.image = self
                .renderer
                .create_buffer(Fourcc::Abgr8888, size.into())
                .map_err(|error| io::Error::other(error.to_string()))?;
            self.size = size;
            self.damage = OutputDamageTracker::from_output(&state.output);
        }
        let mut elements = vec![];
        for window in state.windows.iter().rev() {
            let off: Point<i32, Physical> = window
                .geometry()
                .loc
                .to_physical_precise_round(state.dims.scale);
            elements.extend(window.render_elements::<WaylandSurfaceRenderElement<R>>(
                &mut self.renderer,
                (-off.x, -off.y).into(),
                state.dims.scale.into(),
                1.,
            ));
        }
        let mut fb = self
            .renderer
            .bind(&mut self.image)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let result = self
            .damage
            .render_output(
                &mut self.renderer,
                &mut fb,
                1,
                &elements,
                Color32F::new(0., 0., 0., 0.),
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
        let damaged = result.damage.is_some();
        if let Some(metrics) = &mut self.metrics {
            let pixels = size.0 as u64 * size.1 as u64;
            metrics.draws += 1;
            metrics.damaged += u64::from(damaged);
            metrics.total_pixels += pixels;
            // DamageTracker returns clipped physical rectangles. Overlapping
            // rectangles may overcount; report a conservative upper bound.
            if let Some(damage) = result.damage {
                metrics.damaged_pixels_upper += damage
                    .iter()
                    .map(|r| r.size.w as u64 * r.size.h as u64)
                    .sum::<u64>()
                    .min(pixels);
            }
            metrics
                .render
                .record(render_start.expect("metrics start").elapsed());
        }
        // An XDG toplevel can exist before its first attached buffer.
        // Still service its callbacks, but do not publish the empty canvas.
        // A resize changes the output before GTK commits its resized buffer.
        // Never present a partially transparent canvas containing the old window
        // at the new output size. Still deliver frame callbacks below.
        let ready = state.windows.first().is_some_and(|window| {
            use smithay::wayland::{compositor::with_states, shell::xdg::SurfaceCachedState};
            let target = state.dims.logical;
            let Some(top) = window.toplevel() else {
                return false;
            };
            let min = with_states(top.wl_surface(), |states| {
                states
                    .cached_state
                    .get::<SurfaceCachedState>()
                    .current()
                    .min_size
            });
            let geometry = window.geometry().size;
            top.current_state().size == Some(target.into())
                && geometry.w == target.0.max(min.w)
                && geometry.h == target.1.max(min.h)
        });
        // The current target remains valid when a publication was skipped.
        // A later credit release can publish it without a new surface commit.
        let publication = if !elements.is_empty() && ready {
            let mut frames = state.frames.borrow_mut();
            if damaged {
                frames.mark_pending();
            }
            if frames.is_pending() && !state.paint.blocked() {
                let publication = frames.reserve()?;
                if publication.is_none()
                    && let Some(metrics) = &mut self.metrics
                {
                    metrics.blocked += 1;
                }
                publication
            } else {
                None
            }
        } else {
            None
        };
        let direct_start = start(&self.metrics);
        let direct = publish(
            &mut self.renderer,
            &fb,
            DrawPass {
                sync: &result.sync,
                damaged,
                reallocated,
                size,
                publication,
            },
        )?;
        if direct {
            if let Some(metrics) = &mut self.metrics {
                metrics
                    .direct
                    .record(direct_start.expect("metrics start").elapsed());
            }
        } else if let Some((generation, seq)) = publication {
            let readback_start = start(&self.metrics);
            let map = self
                .renderer
                .copy_framebuffer(&fb, Rectangle::from_size(size.into()), Fourcc::Abgr8888)
                .map_err(|error| io::Error::other(error.to_string()))?;
            if let Some(metrics) = &mut self.metrics {
                metrics
                    .readback
                    .record(readback_start.expect("metrics start").elapsed());
            }
            let map_start = start(&self.metrics);
            let bytes = self
                .renderer
                .map_texture(&map)
                .map_err(|error| io::Error::other(error.to_string()))?;
            if let Some(metrics) = &mut self.metrics {
                metrics
                    .map
                    .record(map_start.expect("metrics start").elapsed());
            }
            // The output damage tracker renders a top-down image into this
            // offscreen target. GLES's mapping flag describes framebuffer
            // coordinates, not a request to reverse these rows a second time.
            if bytes.len() != size.0 as usize * size.1 as usize * 4 {
                return Err(io::Error::other("invalid RGBA readback length"));
            }
            let copy_start = start(&self.metrics);
            let rgba = bytes.to_vec();
            if let Some(metrics) = &mut self.metrics {
                metrics
                    .copy
                    .record(copy_start.expect("metrics start").elapsed());
                metrics.bytes_read += rgba.len() as u64;
            }
            (state.callback)(Event::Frame {
                generation,
                seq,
                width: size.0 as _,
                height: size.1 as _,
                rgba,
            });
        }
        // Smithay defers destruction of mappings and framebuffers. Explicitly
        // collect them after dropping our references: there may not be another
        // render (unchanged/hidden panes), and a no-damage pass skips finish.
        drop(fb);
        drop(elements);
        let cleanup_start = start(&self.metrics);
        self.renderer
            .cleanup_texture_cache()
            .map_err(|error| io::Error::other(error.to_string()))?;
        if let Some(metrics) = &mut self.metrics {
            metrics
                .cleanup
                .record(cleanup_start.expect("metrics start").elapsed());
            metrics.maybe_report();
        }
        if !ready {
            // The committed target buffer must be repainted even if its damage
            // overlaps an earlier, suppressed resize frame.
            self.damage = OutputDamageTracker::from_output(&state.output);
        }
        for window in &state.windows {
            window.send_frame(&state.output, frame_time, None, |_, _| {
                Some(state.output.clone())
            });
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buffer_dimensions_are_checked_with_no_signed_overflow() {
        assert!(bounded_size((4096, 4096), MAX_EDGE));
        assert!(bounded_size((8192, 2048), MAX_EDGE));
        assert!(!bounded_size((8192, 2049), MAX_EDGE));
        assert!(!bounded_size((4096, 1), 2048));
        assert!(!bounded_size((0, 1), MAX_EDGE));
        assert!(!bounded_size((i32::MAX, i32::MAX), MAX_EDGE));
        assert!(!bounded_size((i32::MIN, 1), MAX_EDGE));
    }
    #[test]
    fn bounded_pixels_despite_extreme_scale() {
        for s in [1., f32::NAN, 0., f32::INFINITY, 4.] {
            let d = Dimensions::new([u32::MAX, u32::MAX], s);
            assert!(i64::from(d.physical.0) * i64::from(d.physical.1) <= 16_777_216);
        }
        assert_eq!(Dimensions::new([200, 100], 1.5).physical, (300, 150));
    }
}
