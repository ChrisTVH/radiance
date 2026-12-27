//! Hardware compositing and linux-dmabuf feedback for the private Wayland seat.
use super::{
    Event,
    render::{
        Canvas, bounded_size,
        export::{ExportPool, Release},
    },
    server::State,
};
use radiance_gpu_context::{CanvasFence, ExportDevice};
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
use std::{cell::RefCell, io, os::fd::OwnedFd, rc::Rc, time::Instant};

pub(super) struct GpuCanvas {
    // Native leases are dropped before their producer context.
    pool: Option<ExportPool>,
    proof: Option<CanvasFence>,
    active_request: Option<u64>,
    attempted: bool,
    device_id: u64,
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
                pool: None,
                proof: None,
                active_request: None,
                attempted: false,
                device_id,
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
        let Self {
            canvas,
            pool,
            proof,
            active_request,
            attempted,
            ..
        } = self;
        if *attempted && active_request.is_none() {
            *proof = None;
            return canvas.draw(state);
        }
        canvas.draw_with(state, |renderer, fb, pass| {
            if pass.reallocated {
                *proof = None;
            }
            if pass.damaged {
                // Retain the latest actual native draw, even if no frame
                // credit is free yet. The skipped SyncPoint proves nothing.
                *proof = CanvasFence::from_draw(renderer, pass.sync).ok();
            }
            let Some((generation, seq)) = pass.publication else {
                return Ok(false);
            };
            if active_request.is_none() || matches!(generation, 0 | u64::MAX) || seq == u64::MAX {
                return Ok(false);
            }
            let result = match (pool.as_mut(), proof.as_ref()) {
                (Some(pool), Some(proof)) => pool.publish(
                    (generation, seq),
                    (pass.size.0 as u32, pass.size.1 as u32),
                    renderer,
                    fb,
                    proof,
                ),
                _ => Err(io::Error::other("GPU canvas synchronization unavailable")),
            };
            match result {
                Ok(Some(frame)) => {
                    (state.callback)(Event::DmabufFrame {
                        generation,
                        seq,
                        device_id: frame.device_id,
                        width: frame.width,
                        height: frame.height,
                        modifier: frame.modifier,
                        stride: frame.stride,
                        offset: frame.offset,
                        plane: frame.plane,
                        ready: frame.fence,
                    });
                    Ok(true)
                }
                // No descriptor escaped: the same reserved identity may use
                // RGBA. A readback/context error follows existing recovery.
                Ok(None) | Err(_) => {
                    Self::lose_direct(pool.as_mut(), active_request, state);
                    Ok(false)
                }
            }
        })
    }

    pub(super) fn negotiate(
        &mut self,
        request: u64,
        offer: Option<(u64, Vec<u64>)>,
        state: &State,
    ) -> Option<(u64, u64)> {
        // Never replace a pool that may still own old GPU leases. One direct
        // attempt per host, and explicit RGBA permanently disables export.
        if self.attempted {
            if let Some(pool) = &mut self.pool {
                pool.disable();
            }
            self.active_request = None;
            return None;
        }
        self.attempted = true;
        let (consumer_device, modifiers) = offer?;
        let size = state.dims.physical;
        if !bounded_size(size, self.target_limit.min(self.texture_limit)) {
            return None;
        }
        let renderer = &mut self.canvas.renderer;
        let mut device =
            ExportDevice::new(renderer, self.device_id, consumer_device, &modifiers).ok()?;
        let (buffer, modifier) = device.seed(renderer, size.0 as u32, size.1 as u32).ok()?;
        self.pool = Some(ExportPool::new_seeded(device, buffer));
        self.active_request = Some(request);
        Some((self.device_id, modifier))
    }

    fn lose_direct(pool: Option<&mut ExportPool>, active_request: &mut Option<u64>, state: &State) {
        if let Some(pool) = pool {
            pool.disable();
        }
        if let Some(request) = active_request.take() {
            (state.callback)(Event::FrameTransportLost { request });
        }
    }

    /// True permits the caller to reclaim the matching global transport credit.
    pub(super) fn release(&mut self, id: (u64, u64), now: Instant, state: &State) -> bool {
        match self
            .pool
            .as_mut()
            .map_or(Release::NotExported, |pool| pool.release(id, now))
        {
            Release::NotExported | Release::Released => true,
            Release::Deferred => false,
            Release::RetireSession => self.abandon(id, state),
        }
    }

    pub(super) fn abandon(&mut self, id: (u64, u64), state: &State) -> bool {
        if !self.pool.as_mut().is_some_and(|pool| pool.abandon(id)) {
            return false;
        }
        Self::lose_direct(self.pool.as_mut(), &mut self.active_request, state);
        // Even with no changed pixels, replace the abandoned presentation
        // with a fresh RGBA frame as soon as paint and credits allow.
        state.frames.borrow_mut().mark_pending();
        true
    }

    pub(super) fn pending(&self) -> impl Iterator<Item = ((u64, u64), &OwnedFd, Instant)> {
        self.pool.iter().flat_map(|pool| pool.pending())
    }

    pub(super) fn complete(
        &mut self,
        id: (u64, u64),
        now: Instant,
        poll_ok: bool,
        state: &State,
    ) -> bool {
        match self
            .pool
            .as_mut()
            .map_or(Release::NotExported, |pool| pool.complete(id, now, poll_ok))
        {
            Release::Released => true,
            Release::RetireSession => self.abandon(id, state),
            Release::NotExported | Release::Deferred => false,
        }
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
