use super::{Event, server::State};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Color32F, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            pixman::PixmanRenderer,
        },
    },
    reexports::pixman::Image,
    utils::{Physical, Point, Rectangle},
};
use std::io;
#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) struct Dimensions {
    pub logical: (i32, i32),
    pub physical: (i32, i32),
    pub scale: f64,
}
impl Dimensions {
    pub(super) fn new([w, h]: [u32; 2], scale: f32) -> Self {
        let (w, h) = (w.clamp(1, 8192) as f64, h.clamp(1, 8192) as f64);
        let s = if scale.is_finite() {
            (scale as f64).clamp(0.5, 4.)
        } else {
            1.
        };
        let s = s.min(8192. / w.max(h)).min((16_777_216. / (w * h)).sqrt());
        Self {
            logical: (w as _, h as _),
            physical: ((w * s).floor().max(1.) as _, (h * s).floor().max(1.) as _),
            scale: s,
        }
    }
}
pub(super) struct Canvas {
    renderer: PixmanRenderer,
    image: Image<'static, 'static>,
    size: (i32, i32),
    damage: OutputDamageTracker,
}
impl Canvas {
    pub(super) fn new(state: &State) -> io::Result<Self> {
        let mut renderer = PixmanRenderer::new().map_err(io::Error::other)?;
        let size = state.dims.physical;
        let image = renderer
            .create_buffer(Fourcc::Abgr8888, size.into())
            .map_err(io::Error::other)?;
        Ok(Self {
            renderer,
            image,
            size,
            damage: OutputDamageTracker::from_output(&state.output),
        })
    }
    pub(super) fn invalidate(&mut self, state: &State) {
        self.damage = OutputDamageTracker::from_output(&state.output);
    }
    pub(super) fn draw(&mut self, state: &State) -> io::Result<()> {
        // Match Linux's monotonic clock for Wayland frame timestamps. Use
        // a single sample for every toplevel, popup and subsurface in this
        // render cycle, rather than time since the helper was started.
        let frame_time: std::time::Duration = state.clock.now().into();
        let size = state.dims.physical;
        if self.size != size {
            self.image = self
                .renderer
                .create_buffer(Fourcc::Abgr8888, size.into())
                .map_err(io::Error::other)?;
            self.size = size;
            self.damage = OutputDamageTracker::from_output(&state.output);
        }
        let mut elements = vec![];
        for window in state.windows.iter().rev() {
            let off: Point<i32, Physical> = window
                .geometry()
                .loc
                .to_physical_precise_round(state.dims.scale);
            elements.extend(
                window.render_elements::<WaylandSurfaceRenderElement<PixmanRenderer>>(
                    &mut self.renderer,
                    (-off.x, -off.y).into(),
                    state.dims.scale.into(),
                    1.,
                ),
            );
        }
        let mut fb = self
            .renderer
            .bind(&mut self.image)
            .map_err(io::Error::other)?;
        let result = self
            .damage
            .render_output(
                &mut self.renderer,
                &mut fb,
                1,
                &elements,
                Color32F::new(0., 0., 0., 0.),
            )
            .map_err(io::Error::other)?;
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
        if result.damage.is_some() && !elements.is_empty() && ready {
            let map = self
                .renderer
                .copy_framebuffer(&fb, Rectangle::from_size(size.into()), Fourcc::Abgr8888)
                .map_err(io::Error::other)?;
            let rgba = self
                .renderer
                .map_texture(&map)
                .map_err(io::Error::other)?
                .to_vec();
            (state.callback)(Event::Frame {
                width: size.0 as _,
                height: size.1 as _,
                rgba,
            });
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
    fn bounded_pixels_despite_extreme_scale() {
        for s in [1., f32::NAN, 0., f32::INFINITY, 4.] {
            let d = Dimensions::new([u32::MAX, u32::MAX], s);
            assert!(i64::from(d.physical.0) * i64::from(d.physical.1) <= 16_777_216);
        }
        assert_eq!(Dimensions::new([200, 100], 1.5).physical, (300, 150));
    }
}
