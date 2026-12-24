//! Hardware compositing and linux-dmabuf feedback for the private Wayland seat.
use super::{
    render::{Canvas, bounded_size},
    server::State,
};
use smithay::{
    backend::{
        allocator::{Buffer, dmabuf::Dmabuf},
        renderer::{
            ImportDma,
            gles::{GlesRenderbuffer, GlesRenderer},
        },
    },
    wayland::dmabuf::{
        DmabufFeedback, DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState,
        ImportNotifier,
    },
};
use std::{cell::RefCell, io, rc::Rc};

pub(super) struct GpuCanvas {
    canvas: Canvas<GlesRenderer, GlesRenderbuffer>,
    target_limit: i32,
    texture_limit: i32,
}

impl GpuCanvas {
    fn new(state: &State) -> io::Result<(Self, DmabufFeedback)> {
        let radiance_gpu_context::Context {
            renderer,
            device_id,
            max_renderbuffer_size: target_limit,
            max_texture_size: texture_limit,
        } = radiance_gpu_context::open()?;
        let formats = renderer.dmabuf_formats();
        if formats.iter().next().is_none() || !bounded_size(state.dims.physical, target_limit) {
            return Err(io::Error::other("EGL cannot support the browser canvas"));
        }
        let feedback = DmabufFeedbackBuilder::new(device_id, formats.iter().copied()).build()?;
        let mut canvas = Canvas::new(renderer, state)?;
        canvas.validate_target()?;
        Ok((
            Self {
                canvas,
                target_limit,
                texture_limit,
            },
            feedback,
        ))
    }

    pub(super) fn draw(&mut self, state: &State) -> io::Result<()> {
        if !bounded_size(state.dims.physical, self.target_limit) {
            return Err(io::Error::other(
                "browser canvas exceeds EGL renderbuffer limits",
            ));
        }
        self.canvas.draw(state)
    }

    pub(super) fn invalidate(&mut self, state: &State) {
        self.canvas.invalidate(state);
    }

    fn import(&mut self, dmabuf: &Dmabuf) -> bool {
        let size = dmabuf.size();
        // Smithay validates the DMA-BUF protocol's plane metadata, while EGL
        // verifies driver-specific layout and modifier compatibility. Bound
        // image dimensions before giving an untrusted client buffer to EGL.
        bounded_size((size.w, size.h), self.texture_limit.min(self.target_limit))
            && valid_plane_attributes(dmabuf.num_planes(), dmabuf.offsets(), dmabuf.strides())
            && self.canvas.renderer.has_dmabuf_format(dmabuf.format())
            && self.canvas.renderer.import_dmabuf(dmabuf, None).is_ok()
    }
}

// EGL plane offsets and pitches are GLint values even though the Wayland
// protocol represents both as unsigned integers.
fn valid_plane_attributes(
    count: usize,
    mut offsets: impl Iterator<Item = u32>,
    mut strides: impl Iterator<Item = u32>,
) -> bool {
    (1..=4).contains(&count)
        && offsets.all(|offset| i32::try_from(offset).is_ok())
        && strides.all(|stride| stride > 0 && i32::try_from(stride).is_ok())
}

pub(super) struct GpuState {
    dmabuf: DmabufState,
    canvas: Option<Rc<RefCell<GpuCanvas>>>,
}

impl Default for GpuState {
    fn default() -> Self {
        Self {
            dmabuf: DmabufState::new(),
            canvas: None,
        }
    }
}

impl GpuState {
    pub(super) fn initialize(state: &mut State) -> io::Result<Rc<RefCell<GpuCanvas>>> {
        let (canvas, feedback) = GpuCanvas::new(state)?;
        let canvas = Rc::new(RefCell::new(canvas));
        state
            .gpu
            .dmabuf
            .create_global_with_default_feedback::<State>(&state.handle, &feedback);
        state.gpu.canvas = Some(canvas.clone());
        Ok(canvas)
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.gpu.dmabuf
    }

    fn dmabuf_imported(&mut self, _: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        if self
            .gpu
            .canvas
            .as_ref()
            .is_some_and(|canvas| canvas.borrow_mut().import(&dmabuf))
        {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}
smithay::delegate_dmabuf!(State);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn egl_rejects_plane_values_that_would_wrap_to_negative() {
        let valid = |count, offset, stride| {
            valid_plane_attributes(
                count,
                std::iter::repeat_n(offset, count),
                std::iter::repeat_n(stride, count),
            )
        };
        assert!(valid(1, 0, 4096));
        assert!(valid(4, i32::MAX as u32, i32::MAX as u32));
        assert!(!valid(0, 0, 4096));
        assert!(!valid(5, 0, 4096));
        assert!(!valid(1, 0, 0));
        assert!(!valid(1, i32::MAX as u32 + 1, 4096));
        assert!(!valid(1, 0, i32::MAX as u32 + 1));
    }
}
