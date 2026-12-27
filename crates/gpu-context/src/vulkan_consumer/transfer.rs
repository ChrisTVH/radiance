use super::*;
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caps {
    pub device_id: u64,
    pub modifiers: Vec<u64>,
}
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub device_id: u64,
    pub width: u32,
    pub height: u32,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
    pub plane: BorrowedFd<'a>,
    pub ready: BorrowedFd<'a>,
}
pub struct Consumer {
    ctx: Context,
    caps: Caps,
}
pub struct Target {
    cache: std::collections::VecDeque<((u64, u64), Plane, Arc<Imported>)>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    queue: wgpu::Queue,
    device: wgpu::Device,
    size: [u32; 2],
}
impl Target {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}
pub enum CopyOutcome {
    AwaitSource,
    Submitted(Completion),
}
enum Release {
    Signaled,
    Descriptor(OwnedFd),
}
pub struct Completion {
    release: Result<Release>,
    device: wgpu::Device,
    index: wgpu::SubmissionIndex,
}
impl Completion {
    pub fn status(&self) -> io::Result<FenceStatus> {
        match &self.release {
            Ok(Release::Signaled) => Ok(FenceStatus::Signaled),
            Ok(Release::Descriptor(fd)) => sync_file::fence_status(fd.as_fd()),
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }
    pub fn wait(self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout.min(Duration::from_secs(3));
        let native = match &self.release {
            Ok(Release::Signaled) => Ok(()),
            Ok(Release::Descriptor(fd)) => sync_file::wait_fence(fd.as_fd(), timeout),
            Err(e) => Err(io::Error::other(e.to_string())),
        };
        // A positive native fence may precede WGPU's own completion record.
        // Poll first, then drain callbacks for this exact submit only within
        // the remaining worker budget; no GPU wait on the UI thread.
        self.device
            .poll(wgpu::PollType::Poll)
            .map_err(io::Error::other)?;
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(self.index.clone()),
                timeout: Some(deadline.saturating_duration_since(Instant::now())),
            })
            .map_err(io::Error::other)?;
        native
    }
}
fn bad(msg: &'static str) -> io::Error {
    io::Error::other(msg)
}
struct NativeSync {
    native: Arc<Native>,
    wait: vk::Semaphore,
    signal: vk::Semaphore,
}
impl Drop for NativeSync {
    fn drop(&mut self) {
        // SAFETY: handles are private. The submitted command retains these until completion.
        unsafe {
            self.native.ash.destroy_semaphore(self.wait, None);
            self.native.ash.destroy_semaphore(self.signal, None);
        }
    }
}
impl NativeSync {
    fn new(n: &Arc<Native>, ready: OwnedFd) -> Result<Self> {
        let dev = &n.ash;
        let wait = unsafe { dev.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }?;
        let mut s = Self {
            native: n.clone(),
            wait,
            signal: vk::Semaphore::null(),
        };
        let mut ex = vk::ExportSemaphoreCreateInfo::default().handle_types(SYNC);
        s.signal = unsafe {
            dev.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut ex), None)
        }?;
        let imp = vk::ImportSemaphoreFdInfoKHR::default()
            .semaphore(wait)
            .flags(vk::SemaphoreImportFlags::TEMPORARY)
            .handle_type(SYNC)
            .fd(ready.as_raw_fd());
        // SAFETY: validated signaled SYNC_FD, fresh binary semaphore; Vulkan consumes fd ONLY on success.
        unsafe { n.semfd.import_semaphore_fd(&imp) }?;
        let _ = ready.into_raw_fd();
        Ok(s)
    }
    fn export(&self) -> Result<Release> {
        let info = vk::SemaphoreGetFdInfoKHR::default()
            .semaphore(self.signal)
            .handle_type(SYNC);
        // SAFETY: invoked exactly once, after successful submission of this semaphore's signal.
        let fd = unsafe { self.native.semfd.get_semaphore_fd(&info) }?;
        // SAFETY: successful Vulkan export owns its returned fd, or -1.
        unsafe { release_from_export(fd) }
    }
}
/// Safety: a nonnegative descriptor must come from a successful export that
/// transferred unique ownership of this descriptor.
unsafe fn release_from_export(fd: i32) -> Result<Release> {
    match fd {
        -1 => Ok(Release::Signaled),
        0.. => {
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
            Ok(Release::Descriptor(fd))
        }
        _ => Err(Error::Invalid("invalid native completion descriptor")),
    }
}
impl Consumer {
    pub fn probe(device: &wgpu::Device) -> io::Result<Self> {
        let ctx = Context::new(device).map_err(io::Error::other)?;
        let modifiers = ctx.modifiers().map_err(io::Error::other)?;
        if modifiers.is_empty() || modifiers.len() > 64 {
            return Err(bad("no bounded supported modifier list"));
        }
        let caps = Caps {
            device_id: ctx.node(),
            modifiers,
        };
        Ok(Self { ctx, caps })
    }
    pub fn caps(&self) -> &Caps {
        &self.caps
    }
    pub fn matches_device(&self, d: &wgpu::Device) -> bool {
        self.ctx.1 == *d
    }
    pub fn create_target(&self, q: &wgpu::Queue, size: [u32; 2]) -> io::Result<Target> {
        let d = &self.ctx.1;
        let [w, h] = size;
        if w == 0
            || h == 0
            || w > 8192
            || h > 8192
            || u64::from(w) * u64::from(h) > 16_777_216
            || w.max(h) > d.limits().max_texture_dimension_2d
        {
            return Err(bad("invalid texture geometry"));
        }
        {
            let hal = unsafe { q.as_hal::<Vk>() }.ok_or_else(|| bad("not Vulkan queue"))?;
            if hal.raw_device().handle() != self.ctx.0.ash.handle() {
                return Err(bad("queue/device mismatch"));
            }
        }
        scoped(d, || {
            let texture = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("browser Vulkan delivery"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let mut a = d.create_command_encoder(&Default::default());
            {
                let _ = a.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("initialize private browser texture"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            }
            q.submit([a.finish()]);
            Ok(Target {
                texture,
                view,
                device: d.clone(),
                queue: q.clone(),
                size,
                cache: Default::default(),
            })
        })
    }
    pub fn copy(&self, t: &mut Target, s: Source<'_>) -> io::Result<CopyOutcome> {
        if !self.matches_device(&t.device)
            || [s.width, s.height] != t.size
            || s.device_id != self.caps.device_id
            || !self.caps.modifiers.contains(&s.modifier)
        {
            return Err(bad("frame target mismatch"));
        }
        if sync_file::fence_status(s.ready)? != FenceStatus::Signaled {
            return Ok(CopyOutcome::AwaitSource);
        }
        let g = Plane {
            node: s.device_id,
            width: s.width,
            height: s.height,
            stride: s.stride,
            offset: s.offset,
            modifier: s.modifier,
        };
        let stat = rustix::fs::fstat(s.plane)?;
        let key = (stat.st_dev, stat.st_ino);
        let imported =
            if let Some((_, metadata, entry)) = t.cache.iter().find(|(id, _, _)| *id == key) {
                if *metadata != g {
                    return Err(bad("cached DMA-BUF geometry changed"));
                }
                entry.clone()
            } else {
                let entry = self
                    .ctx
                    .import(g, s.plane.try_clone_to_owned()?)
                    .map_err(io::Error::other)?;
                if t.cache.len() == 2 {
                    t.cache.pop_front();
                }
                t.cache.push_back((key, g, entry.clone()));
                entry
            };
        let sync = Arc::new(
            NativeSync::new(&self.ctx.0, s.ready.try_clone_to_owned()?)
                .map_err(io::Error::other)?,
        );
        scoped(&self.ctx.1, || self.submit(t, imported, sync))
    }
    fn submit(
        &self,
        t: &mut Target,
        src: Arc<Imported>,
        sync: Arc<NativeSync>,
    ) -> io::Result<CopyOutcome> {
        let n = &self.ctx.0;
        let d = &self.ctx.1;
        let mut a = d.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tracked browser transfer destination"),
        });
        a.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: &t.texture,
                selector: None,
                state: wgpu::TextureUses::COPY_DST,
            }),
        );
        let mut b = d.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("borrow and return external browser image"),
        });
        // SAFETY: source owned by Vulkan, never WGPU-tracked. Destination is private, initialized and
        // moved to COPY_DST by A. B is raw-only. Both are submitted together in that order; no raw queue.
        let marker = unsafe {
            b.as_hal_mut::<Vk, _, _>(|hal| {
                let hal = hal.ok_or_else(|| bad("not Vulkan command encoder"))?;
                let target = t
                    .texture
                    .as_hal::<Vk>()
                    .ok_or_else(|| bad("not Vulkan texture"))?;
                let cmd = hal.raw_handle();
                record(n, cmd, src.image, target.raw_handle(), t.size);
                Ok::<_, io::Error>(hal.attach_external_binary_sync(sync.wait, sync.signal))
            })
        }?;
        let b = b.finish();
        // A tracks the destination texture across the entire submission. The
        // queue callback retains only native source/sync; don't capture Device,
        // Queue, or Texture handles (which could keep the WGPU registry alive).
        // The WGPU queue drains pending callbacks before disposing its device.
        let retained = (src, sync.clone());
        b.on_submitted_work_done(move || drop(retained));
        // Never attach a pending semaphore to a global "next submit". Marker proves the signal belongs to B.
        let index = t.queue.submit([a.finish(), b]);
        if marker.state() != wgpu::hal::vulkan::ExternalSubmissionState::Submitted {
            return Err(bad("external copy not submitted"));
        }
        // Even an export failure returns a retirement job: the worker can
        // drain the exact submission without acknowledging the source.
        Ok(CopyOutcome::Submitted(Completion {
            release: sync.export(),
            device: d.clone(),
            index,
        }))
    }
}
unsafe fn record(n: &Native, c: vk::CommandBuffer, src: vk::Image, dst: vk::Image, size: [u32; 2]) {
    let sub = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let bar = |old, new, from, to, read, write| {
        vk::ImageMemoryBarrier::default()
            .old_layout(old)
            .new_layout(new)
            .src_queue_family_index(from)
            .dst_queue_family_index(to)
            .src_access_mask(read)
            .dst_access_mask(write)
            .image(src)
            .subresource_range(sub)
    };
    let all = vk::PipelineStageFlags::ALL_COMMANDS;
    let empty = vk::AccessFlags::empty();
    let transfer = vk::AccessFlags::TRANSFER_READ;
    let general = vk::ImageLayout::GENERAL;
    let source = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
    let layers = vk::ImageSubresourceLayers::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .layer_count(1);
    let copy = vk::ImageCopy::default()
        .src_subresource(layers)
        .dst_subresource(layers)
        .extent(vk::Extent3D {
            width: size[0],
            height: size[1],
            depth: 1,
        });
    // SAFETY: exact-submission semaphore orders producer and consumer. Acquire the negotiated image
    // from FOREIGN, consume it, then release to GENERAL before signaling the same submission's return.
    unsafe {
        n.ash.cmd_pipeline_barrier(
            c,
            all,
            all,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[bar(
                general,
                source,
                vk::QUEUE_FAMILY_FOREIGN_EXT,
                n.family,
                empty,
                transfer,
            )],
        );
        n.ash.cmd_copy_image(
            c,
            src,
            source,
            dst,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[copy],
        );
        n.ash.cmd_pipeline_barrier(
            c,
            all,
            all,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[bar(
                source,
                general,
                n.family,
                vk::QUEUE_FAMILY_FOREIGN_EXT,
                transfer,
                empty,
            )],
        );
    }
}

fn scoped<T>(d: &wgpu::Device, op: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    use std::{
        future::Future,
        pin::pin,
        task::{Poll, Waker},
    };
    for filter in [
        wgpu::ErrorFilter::Validation,
        wgpu::ErrorFilter::OutOfMemory,
        wgpu::ErrorFilter::Internal,
    ] {
        d.push_error_scope(filter);
    }
    let result = op();
    let mut error = None;
    for _ in 0..3 {
        let mut f = pin!(d.pop_error_scope());
        match f
            .as_mut()
            .poll(&mut std::task::Context::from_waker(Waker::noop()))
        {
            Poll::Ready(None) => {}
            Poll::Ready(Some(e)) => {
                error = Some(io::Error::other(e.to_string()));
            }
            Poll::Pending => {
                error = Some(bad("unconfirmed Vulkan error scope"));
            }
        }
    }
    if let Some(e) = error {
        return Err(e);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_sync_fd_sentinel() {
        assert!(matches!(
            unsafe { release_from_export(-1) },
            Ok(Release::Signaled)
        ));
        assert!(unsafe { release_from_export(-2) }.is_err());
    }
    #[test]
    fn exported_descriptor_retains_ownership_and_cloexec() {
        use std::os::fd::IntoRawFd;
        let fd: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
        // This is only ownership classification; it is not a real fence.
        let Ok(Release::Descriptor(fd)) = (unsafe { release_from_export(fd.into_raw_fd()) }) else {
            panic!("descriptor rejected")
        };
        assert!(
            rustix::io::fcntl_getfd(&fd)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );
    }
}
