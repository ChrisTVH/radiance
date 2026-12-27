//! DMA-BUF copy into an ordinary, initialized texture of the actual GLES
//! presentation device. No CPU pixel access and no GPU waits in this module's
//! renderer-thread calls. External ownership and frame receipts are separate.
use crate::{FenceStatus, fence_status, linux, wait_fence};
use glow::HasContext as _;
use smithay::backend::egl::ffi::egl::{self, types::*};
use std::{
    ffi::{CStr, c_char, c_void},
    future::Future,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    path::Path,
    pin::pin,
    task::{Context, Poll, Waker},
    time::Duration,
};
use wgpu::hal::{
    api::Gles,
    gles::{AdapterContext, TextureInner},
};

const INVALID_MODIFIER: u64 = 0x00ff_ffff_ffff_ffff;
const MAX_MODIFIERS: usize = 64;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 16_777_216;
const AB24: i32 = u32::from_le_bytes(*b"AB24") as i32;

type Import = unsafe extern "system" fn(u32, *const c_void);

fn fail(message: &'static str) -> io::Error {
    io::Error::other(message)
}
fn require(ok: bool, message: &'static str) -> io::Result<()> {
    ok.then_some(()).ok_or_else(|| fail(message))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caps {
    pub device_id: u64,
    pub modifiers: Vec<u64>,
}

/// Fixed AB24 (RGBA byte order) single-plane import. The source must be an
/// authenticated producer lease whose storage cannot be rewritten before
/// consumer completion. No implicit modifier or additional plane support.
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
impl Source<'_> {
    fn extent(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    fn validate(&self, caps: &Caps, device_limit: u32) -> io::Result<()> {
        require(
            self.device_id == caps.device_id && caps.modifiers.contains(&self.modifier),
            "unnegotiated DMA-BUF device or modifier",
        )?;
        require(
            valid_size(self.extent(), device_limit),
            "invalid DMA-BUF dimensions",
        )?;
        require(
            self.modifier != INVALID_MODIFIER
                && self.stride >= self.width * 4
                && self.stride <= i32::MAX as u32
                && self.offset <= i32::MAX as u32,
            "invalid DMA-BUF plane layout",
        )?;
        // For explicit tiled layouts EGL still decides completeness; the
        // minimum row span and FD size are checked without CPU mapping.
        let end = u64::from(self.offset)
            + u64::from(self.stride) * u64::from(self.height - 1)
            + u64::from(self.width) * 4;
        let stat = rustix::fs::fstat(self.plane)?;
        require(
            stat.st_size > 0 && end <= stat.st_size as u64,
            "DMA-BUF plane exceeds backing size",
        )?;
        // Linux DMA_BUF_MAGIC (uapi linux/magic.h): distinguish the
        // dedicated DMA-BUF filesystem from a regular/anonymous test FD.
        require(
            rustix::fs::fstatfs(self.plane)?.f_type == 0x444d4142,
            "not a DMA-BUF descriptor",
        )
    }
}
fn valid_size([w, h]: [u32; 2], limit: u32) -> bool {
    w > 0
        && h > 0
        && w <= limit.min(MAX_DIMENSION)
        && h <= limit.min(MAX_DIMENSION)
        && u64::from(w) * u64::from(h) <= MAX_PIXELS
}

pub struct Target {
    device: wgpu::Device,
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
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

/// Own an actual consumer completion sync-file and retain a producer plane
/// lease FD until the worker finishes. Callers must keep the source-side slot
/// uncredited until positive matching completion; never acknowledge on drop.
pub struct Completion {
    fence: OwnedFd,
    _plane: OwnedFd,
}
impl Completion {
    pub fn status(&self) -> io::Result<FenceStatus> {
        fence_status(self.fence.as_fd())
    }
    /// Worker-only wait. Any timeout/error means retire the slot/epoch, not ACK.
    pub fn wait(self, timeout: Duration) -> io::Result<()> {
        wait_fence(self.fence.as_fd(), timeout)
    }
}

// Use the actual WGPU EGL loader, not a global Smithay display owner or a
// second EGL library/context. These exact ABI types match Khronos EGL
// extensions and generated Smithay bindings. No raw pointer is retained.
struct EglApi {
    query_display: unsafe extern "system" fn(EGLDisplay, EGLint, *mut EGLAttrib) -> EGLBoolean,
    query_device: unsafe extern "system" fn(EGLDeviceEXT, EGLint) -> *const c_char,
    query_modifiers: unsafe extern "system" fn(
        EGLDisplay,
        EGLint,
        EGLint,
        *mut EGLuint64KHR,
        *mut EGLBoolean,
        *mut EGLint,
    ) -> EGLBoolean,
    create_image: unsafe extern "system" fn(
        EGLDisplay,
        EGLContext,
        EGLenum,
        EGLClientBuffer,
        *const EGLint,
    ) -> EGLImageKHR,
    destroy_image: unsafe extern "system" fn(EGLDisplay, EGLImageKHR) -> EGLBoolean,
    create_sync: unsafe extern "system" fn(EGLDisplay, EGLenum, *const EGLAttrib) -> EGLSync,
    duplicate_fence: unsafe extern "system" fn(EGLDisplay, EGLSyncKHR) -> EGLint,
    destroy_sync: unsafe extern "system" fn(EGLDisplay, EGLSync) -> EGLBoolean,
    import: Import,
}
impl EglApi {
    fn load(context: &AdapterContext) -> io::Result<Self> {
        let instance = context
            .egl_instance()
            .ok_or_else(|| fail("missing EGL instance"))?;
        macro_rules! load {
            ($symbol:literal, $ty:ty) => {{
                let p = instance
                    .get_proc_address($symbol)
                    .ok_or_else(|| fail("missing EGL/GL extension entry point"))?;
                // SAFETY: named EGL/GLES symbol resolved by the same loader
                // that owns this device; exact specified system ABI.
                unsafe { std::mem::transmute::<extern "system" fn(), $ty>(p) }
            }};
        }
        Ok(Self {
            query_display: load!(
                "eglQueryDisplayAttribEXT",
                unsafe extern "system" fn(EGLDisplay, EGLint, *mut EGLAttrib) -> EGLBoolean
            ),
            query_device: load!(
                "eglQueryDeviceStringEXT",
                unsafe extern "system" fn(EGLDeviceEXT, EGLint) -> *const c_char
            ),
            query_modifiers: load!(
                "eglQueryDmaBufModifiersEXT",
                unsafe extern "system" fn(
                    EGLDisplay,
                    EGLint,
                    EGLint,
                    *mut EGLuint64KHR,
                    *mut EGLBoolean,
                    *mut EGLint,
                ) -> EGLBoolean
            ),
            create_image: load!(
                "eglCreateImageKHR",
                unsafe extern "system" fn(
                    EGLDisplay,
                    EGLContext,
                    EGLenum,
                    EGLClientBuffer,
                    *const EGLint,
                ) -> EGLImageKHR
            ),
            destroy_image: load!(
                "eglDestroyImageKHR",
                unsafe extern "system" fn(EGLDisplay, EGLImageKHR) -> EGLBoolean
            ),
            create_sync: load!(
                "eglCreateSync",
                unsafe extern "system" fn(EGLDisplay, EGLenum, *const EGLAttrib) -> EGLSync
            ),
            duplicate_fence: load!(
                "eglDupNativeFenceFDANDROID",
                unsafe extern "system" fn(EGLDisplay, EGLSyncKHR) -> EGLint
            ),
            destroy_sync: load!(
                "eglDestroySync",
                unsafe extern "system" fn(EGLDisplay, EGLSync) -> EGLBoolean
            ),
            import: load!("glEGLImageTargetTexture2DOES", Import),
        })
    }
    fn node(&self, dpy: EGLDisplay) -> io::Result<u64> {
        let mut device: EGLAttrib = 0;
        // SAFETY: active guarded display and one initialized EGLAttrib output.
        require(
            unsafe { (self.query_display)(dpy, egl::DEVICE_EXT as i32, &mut device) } == egl::TRUE
                && device != 0,
            "consumer EGL device query failed",
        )?;
        let device = device as EGLDeviceEXT;
        // SAFETY: device supplied by its own EGL display; strings consumed
        // immediately, never retained beyond the guarded context.
        let ext = unsafe { checked_string((self.query_device)(device, egl::EXTENSIONS as i32))? };
        require(
            has_extension(&ext, "EGL_EXT_device_drm_render_node"),
            "consumer render node unknown",
        )?;
        let path = unsafe {
            checked_string((self.query_device)(
                device,
                egl::DRM_RENDER_NODE_FILE_EXT as i32,
            ))?
        };
        linux::render_node(Path::new(&path))
    }
    fn modifiers(&self, dpy: EGLDisplay) -> io::Result<Vec<u64>> {
        let mut count = 0;
        // SAFETY: actual live guarded display, positive bounded count,
        // exact arrays initialized to the driver-reported capacity below.
        require(
            unsafe {
                (self.query_modifiers)(
                    dpy,
                    AB24,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut count,
                )
            } == egl::TRUE
                && (1..=4096).contains(&count),
            "consumer modifier count invalid",
        )?;
        let mut modifiers = vec![0; count as usize];
        let mut external = vec![egl::FALSE; count as usize];
        let mut actual = 0;
        require(
            unsafe {
                (self.query_modifiers)(
                    dpy,
                    AB24,
                    count,
                    modifiers.as_mut_ptr(),
                    external.as_mut_ptr(),
                    &mut actual,
                )
            } == egl::TRUE
                && (0..=count).contains(&actual),
            "consumer modifier query failed",
        )?;
        let mut supported: Vec<_> = modifiers
            .into_iter()
            .zip(external)
            .take(actual as usize)
            .filter_map(|(m, external)| {
                (external == egl::FALSE && m != INVALID_MODIFIER).then_some(m)
            })
            .collect();
        supported.sort_unstable();
        supported.dedup();
        supported.truncate(MAX_MODIFIERS);
        require(
            !supported.is_empty(),
            "no importable explicit AB24 modifiers",
        )?;
        Ok(supported)
    }

    fn export_completion(&self, dpy: EGLDisplay, gl: &glow::Context) -> io::Result<OwnedFd> {
        // SAFETY: current exact native GLES context under its lock, all raw
        // copy commands already issued. Native fence is inserted AFTER copy.
        let sync =
            unsafe { (self.create_sync)(dpy, egl::SYNC_NATIVE_FENCE_ANDROID, std::ptr::null()) };
        require(
            sync != egl::NO_SYNC,
            "consumer native fence creation failed",
        )?;
        // Android native fence fd is created/associated upon flush.
        unsafe {
            gl.flush();
        }
        let raw = unsafe { (self.duplicate_fence)(dpy, sync) };
        let destroyed = unsafe { (self.destroy_sync)(dpy, sync) } == egl::TRUE;
        require(raw >= 0, "consumer native fence export failed")?;
        // SAFETY: successful eglDupNativeFenceFDANDROID transfers ownership.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        require(destroyed, "consumer native fence cleanup failed")?;
        require(
            unsafe { gl.get_error() } == glow::NO_ERROR,
            "consumer native fence GL error",
        )?;
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
        fence_status(fd.as_fd())?; // both pending and positive are valid here
        Ok(fd)
    }
}

unsafe fn checked_string(p: *const c_char) -> io::Result<String> {
    require(!p.is_null(), "missing EGL string")?;
    // SAFETY: caller supplies actual EGL-returned NUL-terminated string.
    Ok(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}
fn has_extension(extensions: &str, extension: &str) -> bool {
    extensions.split_ascii_whitespace().any(|s| s == extension)
}
fn current_display(context: &AdapterContext) -> io::Result<EGLDisplay> {
    let instance = context
        .egl_instance()
        .ok_or_else(|| fail("missing EGL instance"))?;
    let raw = context
        .raw_display()
        .ok_or_else(|| fail("missing EGL display"))?
        .as_ptr();
    let current = instance.get_current_display().map(|d| d.as_ptr());
    let current_context = instance.get_current_context().map(|c| c.as_ptr());
    require(
        current == Some(raw)
            && current_context == Some(context.raw_context())
            && !context.raw_context().is_null(),
        "actual GLES context is not current",
    )?;
    Ok(raw)
}

pub struct Consumer {
    device: wgpu::Device,
    api: EglApi,
    caps: Caps,
    limit: u32,
}
impl Consumer {
    /// Run on the actual Iced WGPU render-device thread once per device.
    pub fn probe(device: &wgpu::Device) -> io::Result<Self> {
        // SAFETY: inspect the live device without destroying/using an
        // unowned resource; all raw calls are serialized by its context lock.
        let hal =
            unsafe { device.as_hal::<Gles>() }.ok_or_else(|| fail("actual device is not GLES"))?;
        let context = hal.context();
        require(
            context.egl_version().is_some_and(|v| v >= (1, 5)),
            "native EGL 1.5 required",
        )?;
        let instance = context
            .egl_instance()
            .ok_or_else(|| fail("missing EGL instance"))?;
        let display = *context
            .raw_display()
            .ok_or_else(|| fail("missing EGL display"))?;
        let gl = context.lock();
        let dpy = current_display(context)?;
        let client = instance
            .query_string(None, egl::EXTENSIONS as i32)
            .map_err(io::Error::other)?
            .to_string_lossy();
        for ext in ["EGL_EXT_device_base", "EGL_EXT_device_query"] {
            require(
                has_extension(&client, ext),
                "consumer EGL device capability unavailable",
            )?;
        }
        let ext = instance
            .query_string(Some(display), egl::EXTENSIONS as i32)
            .map_err(io::Error::other)?
            .to_string_lossy();
        for extension in [
            "EGL_EXT_image_dma_buf_import",
            "EGL_EXT_image_dma_buf_import_modifiers",
            "EGL_KHR_image_base",
            "EGL_ANDROID_native_fence_sync",
        ] {
            require(
                has_extension(&ext, extension),
                "consumer EGL DMA-BUF or native fence extension unavailable",
            )?;
        }
        require(
            gl.supported_extensions().contains("GL_OES_EGL_image"),
            "consumer GLES EGLImage extension unavailable",
        )?;
        // SAFETY: actual GLES context made current by its lock.
        let renderer = unsafe { gl.get_parameter_string(glow::RENDERER) };
        require(
            linux::hardware_renderer(&renderer),
            "software consumer not eligible",
        )?;
        let api = EglApi::load(context)?;
        let device_id = api.node(dpy)?;
        let modifiers = api.modifiers(dpy)?;
        let native_limit = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) };
        require(
            native_limit > 0 && unsafe { gl.get_error() } == glow::NO_ERROR,
            "consumer native capability query failed",
        )?;
        let limit = device
            .limits()
            .max_texture_dimension_2d
            .min(native_limit as u32)
            .min(MAX_DIMENSION);
        Ok(Self {
            device: device.clone(),
            api,
            caps: Caps {
                device_id,
                modifiers,
            },
            limit,
        })
    }

    pub fn caps(&self) -> &Caps {
        &self.caps
    }
    pub fn matches_device(&self, device: &wgpu::Device) -> bool {
        self.device == *device
    }

    /// Tracked initialization on the actual matching Iced queue. GLES HAL
    /// submit executes commands in its current context before returning;
    /// the subsequent raw blit is ordered after this clear without CPU wait.
    pub fn create_target(&self, queue: &wgpu::Queue, size: [u32; 2]) -> io::Result<Target> {
        require(
            valid_size(size, self.limit),
            "target texture exceeds device limits",
        )?;
        // Native WGPU 27 error scopes resolve immediately. Reject unexpected
        // pending state instead of waiting for GPU or ignoring validation.
        let device = &self.device;
        for filter in [
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
        ] {
            device.push_error_scope(filter);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("browser native-copy stream texture"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Product uses iced web-colors (no gamma correction). No sRGB
            // reinterpretation or unverified conversion is allowed here.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("initialize native-copy stream texture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }
        queue.submit([encoder.finish()]);
        let mut valid = true;
        for _ in 0..3 {
            let mut result = pin!(device.pop_error_scope());
            valid &= matches!(
                result
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(None)
            );
        }
        require(valid, "tracked destination initialization failed")?;
        Ok(Target {
            device: device.clone(),
            size,
            texture,
            view,
        })
    }

    /// Never blocks on a fence. A successful return only proves native GPU
    /// commands were enqueued; the producer credit still requires completion.
    /// The caller must retire a slot after any error (even during cleanup).
    pub fn copy(&self, target: &mut Target, source: Source<'_>) -> io::Result<CopyOutcome> {
        require(
            target.device == self.device && target.size == source.extent(),
            "copy target/device mismatch",
        )?;
        source.validate(&self.caps, self.limit)?;
        if fence_status(source.ready)? == FenceStatus::Active {
            return Ok(CopyOutcome::AwaitSource);
        }
        // Hold the source independently through completion. Controller owns
        // lease identity and must never ack failed/abandoned work.
        let lease_fd = source.plane.try_clone_to_owned()?;
        // SAFETY: destination created/initialized by this consumer for its
        // exact device; the guards retain native resource lifetimes. Raw
        // copy and WGPU submits use the same serialized GLES context. No
        // raw destruction of the WGPU-owned texture.
        let hal = unsafe { self.device.as_hal::<Gles>() }
            .ok_or_else(|| fail("consumer device changed"))?;
        let hal_target = unsafe { target.texture.as_hal::<Gles>() }
            .ok_or_else(|| fail("consumer target unavailable"))?;
        let raw = match hal_target.inner {
            TextureInner::Texture { raw, target } if target == glow::TEXTURE_2D => raw,
            _ => return Err(fail("destination is not a GLES 2D texture")),
        };
        let context = hal.context();
        let gl = context.lock();
        let dpy = current_display(context)?;
        require(
            unsafe { gl.get_error() } == glow::NO_ERROR,
            "pre-existing GLES error",
        )?;
        let attrs = [
            // Import already-rendered producer pixels; if preservation is not
            // supported, EGL must fail rather than return undefined contents.
            egl::IMAGE_PRESERVED_KHR as i32,
            egl::TRUE as i32,
            egl::WIDTH as i32,
            source.width as i32,
            egl::HEIGHT as i32,
            source.height as i32,
            egl::LINUX_DRM_FOURCC_EXT as i32,
            AB24,
            egl::DMA_BUF_PLANE0_FD_EXT as i32,
            source.plane.as_raw_fd(),
            egl::DMA_BUF_PLANE0_OFFSET_EXT as i32,
            source.offset as i32,
            egl::DMA_BUF_PLANE0_PITCH_EXT as i32,
            source.stride as i32,
            egl::DMA_BUF_PLANE0_MODIFIER_LO_EXT as i32,
            source.modifier as u32 as i32,
            egl::DMA_BUF_PLANE0_MODIFIER_HI_EXT as i32,
            (source.modifier >> 32) as u32 as i32,
            egl::NONE as i32,
        ];
        // SAFETY: current live display; validated one-plane explicit layout,
        // retained producer FD (EGL borrows, does not take ownership), null
        // client buffer and context as required by DMA-BUF image import.
        let image = unsafe {
            (self.api.create_image)(
                dpy,
                egl::NO_CONTEXT,
                egl::LINUX_DMA_BUF_EXT,
                std::ptr::null(),
                attrs.as_ptr(),
            )
        };
        require(
            image != egl::NO_IMAGE_KHR,
            "consumer EGLImage import failed",
        )?;
        let result = unsafe { blit(&gl, self.api.import, image, raw, target.size) };
        // EGL image lifetime through submitted blit; GL texture/FBO deletion
        // is deferred by its driver while commands reference the image.
        let destroyed = unsafe { (self.api.destroy_image)(dpy, image) } == egl::TRUE;
        require(destroyed, "consumer EGLImage cleanup failed")?;
        result?;
        let fence = self.api.export_completion(dpy, &gl)?;
        Ok(CopyOutcome::Submitted(Completion {
            fence,
            _plane: lease_fd,
        }))
    }
}

/// Exact state changes of a private read/draw framebuffer copy. Call only
/// with the owning WGPU GLES context locked/current and live guarded target.
unsafe fn blit(
    gl: &glow::Context,
    import: Import,
    image: EGLImageKHR,
    raw_dst: glow::Texture,
    [width, height]: [u32; 2],
) -> io::Result<()> {
    // SAFETY: provided current context and valid resources, private FBOs,
    // exact native entrypoint. Restore every GL state we modify regardless
    // of outcome; never delete a WGPU-owned texture/framebuffer.
    unsafe {
        let old_tex = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        let old_read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
        let old_draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        let scissor = gl.is_enabled(glow::SCISSOR_TEST);
        let (mut src, mut rf, mut df) = (None, None, None);
        let result = (|| {
            src = Some(
                gl.create_texture()
                    .map_err(|_| fail("source GLES texture allocation failed"))?,
            );
            gl.bind_texture(glow::TEXTURE_2D, src);
            import(glow::TEXTURE_2D, image.cast());
            require(
                gl.get_error() == glow::NO_ERROR,
                "consumer GL EGLImage binding failed",
            )?;
            rf = Some(
                gl.create_framebuffer()
                    .map_err(|_| fail("read framebuffer allocation failed"))?,
            );
            df = Some(
                gl.create_framebuffer()
                    .map_err(|_| fail("draw framebuffer allocation failed"))?,
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, rf);
            gl.framebuffer_texture_2d(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                src,
                0,
            );
            require(
                gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE,
                "imported image framebuffer incomplete",
            )?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, df);
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(raw_dst),
                0,
            );
            require(
                gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE,
                "destination framebuffer incomplete",
            )?;
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(
                0,
                0,
                width as i32,
                height as i32,
                0,
                0,
                width as i32,
                height as i32,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            require(gl.get_error() == glow::NO_ERROR, "GPU-only blit failed")
        })();
        if scissor {
            gl.enable(glow::SCISSOR_TEST);
        } else {
            gl.disable(glow::SCISSOR_TEST);
        }
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, old_read);
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, old_draw);
        gl.bind_texture(glow::TEXTURE_2D, old_tex);
        if let Some(f) = rf {
            gl.delete_framebuffer(f);
        }
        if let Some(f) = df {
            gl.delete_framebuffer(f);
        }
        if let Some(t) = src {
            gl.delete_texture(t);
        }
        result.and_then(|()| require(gl.get_error() == glow::NO_ERROR, "GLES cleanup failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_target_dimensions() {
        assert!(valid_size([127, 65], 8192));
        assert!(valid_size([4096, 4096], 8192));
        assert!(!valid_size([8192, 8192], 8192));
        assert!(!valid_size([0, 1], 8192));
        assert!(!valid_size([257, 131], 256));
        assert!(!valid_size([u32::MAX, u32::MAX], u32::MAX));
    }
}
