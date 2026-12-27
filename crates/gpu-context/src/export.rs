//! Optional single-plane GBM allocations designed for external GPU sharing.
use crate::linux::render_node;
use smithay::{
    backend::{
        allocator::{
            Buffer, Fourcc, Modifier,
            dmabuf::{Dmabuf, DmabufFlags},
        },
        egl::{EGLDevice, fence::EGLFence, ffi::egl},
        renderer::{
            Bind, Blit, Texture, TextureFilter,
            gles::{GlesRenderer, GlesTarget},
            sync::SyncPoint,
        },
    },
    utils::Rectangle,
};
use std::{
    ffi::{c_char, c_int, c_uint, c_void},
    io,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    ptr::NonNull,
    rc::Rc,
};
const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const MAX_MODIFIERS: usize = 256;
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}
struct Library(NonNull<c_void>);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: owns one successful dlopen; all GBM objects/calls have ended.
        unsafe {
            dlclose(self.0.as_ptr());
        }
    }
}
type Raw = *mut c_void;
struct Api {
    create_device: unsafe extern "C" fn(c_int) -> Raw,
    destroy_device: unsafe extern "C" fn(Raw),
    plane_count_for_modifier: unsafe extern "C" fn(Raw, u32, u64) -> c_int,
    create_bo: unsafe extern "C" fn(Raw, u32, u32, u32, *const u64, c_uint, u32) -> Raw,
    destroy_bo: unsafe extern "C" fn(Raw),
    width: unsafe extern "C" fn(Raw) -> u32,
    height: unsafe extern "C" fn(Raw) -> u32,
    format: unsafe extern "C" fn(Raw) -> u32,
    modifier: unsafe extern "C" fn(Raw) -> u64,
    plane_count: unsafe extern "C" fn(Raw) -> c_int,
    offset: unsafe extern "C" fn(Raw, c_int) -> u32,
    stride: unsafe extern "C" fn(Raw, c_int) -> u32,
    export_fd: unsafe extern "C" fn(Raw, c_int) -> c_int,
    _library: Library,
}
impl Api {
    fn open() -> io::Result<Self> {
        // SAFETY: fixed SONAME, nul terminated. Linux RTLD_NOW | RTLD_LOCAL.
        let library = Library(
            NonNull::new(unsafe { dlopen(c"libgbm.so.1".as_ptr(), 2) })
                .ok_or_else(|| io::Error::other("GBM export library unavailable"))?,
        );
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                // SAFETY: exact symbol/signature from public Mesa GBM header;
                // POSIX dlsym result is cast to matching function pointer.
                // The library remains alive in Api through all native calls.
                let ptr = NonNull::new(unsafe {
                    dlsym(library.0.as_ptr(), concat!($name, "\0").as_ptr().cast())
                })
                .ok_or_else(|| io::Error::other("GBM export ABI unavailable"))?;
                unsafe { std::mem::transmute::<Raw, $ty>(ptr.as_ptr()) }
            }};
        }
        Ok(Self {
            create_device: symbol!("gbm_create_device", unsafe extern "C" fn(c_int) -> Raw),
            destroy_device: symbol!("gbm_device_destroy", unsafe extern "C" fn(Raw)),
            plane_count_for_modifier: symbol!(
                "gbm_device_get_format_modifier_plane_count",
                unsafe extern "C" fn(Raw, u32, u64) -> c_int
            ),
            create_bo: symbol!(
                "gbm_bo_create_with_modifiers2",
                unsafe extern "C" fn(Raw, u32, u32, u32, *const u64, c_uint, u32) -> Raw
            ),
            destroy_bo: symbol!("gbm_bo_destroy", unsafe extern "C" fn(Raw)),
            width: symbol!("gbm_bo_get_width", unsafe extern "C" fn(Raw) -> u32),
            height: symbol!("gbm_bo_get_height", unsafe extern "C" fn(Raw) -> u32),
            format: symbol!("gbm_bo_get_format", unsafe extern "C" fn(Raw) -> u32),
            modifier: symbol!("gbm_bo_get_modifier", unsafe extern "C" fn(Raw) -> u64),
            plane_count: symbol!("gbm_bo_get_plane_count", unsafe extern "C" fn(Raw) -> c_int),
            offset: symbol!("gbm_bo_get_offset", unsafe extern "C" fn(Raw, c_int) -> u32),
            stride: symbol!(
                "gbm_bo_get_stride_for_plane",
                unsafe extern "C" fn(Raw, c_int) -> u32
            ),
            export_fd: symbol!(
                "gbm_bo_get_fd_for_plane",
                unsafe extern "C" fn(Raw, c_int) -> c_int
            ),
            _library: library,
        })
    }
}
struct Device {
    api: Api,
    raw: NonNull<c_void>,
    _fd: OwnedFd,
}
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: last owner; BOs destroyed, fd and library retained.
        unsafe { (self.api.destroy_device)(self.raw.as_ptr()) }
    }
}
struct Bo {
    raw: NonNull<c_void>,
    device: Rc<Device>,
}
impl Drop for Bo {
    fn drop(&mut self) {
        // SAFETY: owned BO; retained device and library live.
        unsafe { (self.device.api.destroy_bo)(self.raw.as_ptr()) }
    }
}
/// Fixed DRM ABGR8888 (AB24), plane 0, explicit modifier. No mapped pixels.
pub struct Export {
    pub device_id: u64,
    pub width: u32,
    pub height: u32,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
    pub plane: OwnedFd,
    pub fence: OwnedFd,
}
/// Allocation retained until the compositor confirms consumer completion.
pub struct ExportBuffer {
    dmabuf: Dmabuf,
    _bo: Bo,
}
impl ExportBuffer {
    pub fn size(&self) -> (u32, u32) {
        let s = self.dmabuf.size();
        (s.w as u32, s.h as u32)
    }
}
/// Proof of the most recent actual GPU draw. The compositor invalidates it
/// whenever the private canvas is replaced or a damaged render fails.
pub struct CanvasFence {
    fence: EGLFence,
    context: egl::types::EGLContext,
}
impl CanvasFence {
    pub fn from_draw(renderer: &GlesRenderer, sync: &SyncPoint) -> io::Result<Self> {
        let fence = sync
            .get::<EGLFence>()
            .filter(|fence| fence.is_native())
            .ok_or_else(|| io::Error::other("canvas draw lacks native EGL synchronization"))?
            .clone();
        Ok(Self {
            fence,
            context: renderer.egl_context().get_context_handle(),
        })
    }
}
/// Optional native allocation capability bound to the exact producer context.
/// Publication generations/credits are owned by the compositor.
pub struct ExportDevice {
    device: Rc<Device>,
    device_id: u64,
    context: egl::types::EGLContext,
    modifiers: Vec<u64>,
}
impl ExportDevice {
    pub fn new(
        renderer: &GlesRenderer,
        device_id: u64,
        consumer_device: u64,
        consumer_modifiers: &[u64],
    ) -> io::Result<Self> {
        if device_id != consumer_device
            || consumer_modifiers.is_empty()
            || consumer_modifiers.len() > MAX_MODIFIERS
        {
            return Err(io::Error::other("incompatible GPU export capabilities"));
        }
        let display = renderer.egl_context().display();
        if !EGLFence::supports_importing(display) {
            return Err(io::Error::other("native EGL fences unavailable"));
        }
        let actual = EGLDevice::device_for_display(display).map_err(io::Error::other)?;
        let path = actual
            .render_device_path()
            .map_err(io::Error::other)?
            .canonicalize()?;
        if actual.is_software() || render_node(&path)? != device_id {
            return Err(io::Error::other("EGL export render-node mismatch"));
        }
        let mut modifiers: Vec<_> = display
            .dmabuf_render_formats()
            .iter()
            .filter(|f| f.code == Fourcc::Abgr8888 && f.modifier != Modifier::Invalid)
            .map(|f| u64::from(f.modifier))
            .filter(|m| consumer_modifiers.contains(m))
            .collect();
        modifiers.sort_unstable();
        modifiers.dedup();
        if modifiers.is_empty() {
            return Err(io::Error::other("no common explicit AB24 modifier"));
        }
        let api = Api::open()?;
        use rustix::fs::{FileType, Mode, OFlags};
        let fd = rustix::fs::open(
            &path,
            OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let meta = rustix::fs::fstat(&fd)?;
        if meta.st_rdev != device_id
            || FileType::from_raw_mode(meta.st_mode) != FileType::CharacterDevice
        {
            return Err(io::Error::other("opened different DRM device"));
        }
        // SAFETY: independently opened verified render-node fd retained by Device.
        let raw = NonNull::new(unsafe { (api.create_device)(fd.as_raw_fd()) })
            .ok_or_else(|| io::Error::other("GBM device creation failed"))?;
        let device = Rc::new(Device { api, raw, _fd: fd });
        modifiers.retain(|modifier| {
            // SAFETY: live device and explicit negotiated format/modifier.
            unsafe {
                (device.api.plane_count_for_modifier)(
                    raw.as_ptr(),
                    Fourcc::Abgr8888 as u32,
                    *modifier,
                ) == 1
            }
        });
        if modifiers.is_empty() {
            return Err(io::Error::other("no common single-plane GBM modifier"));
        }
        Ok(Self {
            device,
            device_id,
            context: renderer.egl_context().get_context_handle(),
            modifiers,
        })
    }
    /// Select the actual modifier of a bound allocation before advertising
    /// it to the consumer. Subsequent sizes must use this same modifier.
    pub fn seed(
        &mut self,
        renderer: &mut GlesRenderer,
        width: u32,
        height: u32,
    ) -> io::Result<(ExportBuffer, u64)> {
        if renderer.egl_context().get_context_handle() != self.context {
            return Err(io::Error::other("GPU export context mismatch"));
        }
        let mut buffer = self.allocate(width, height)?;
        let modifier = u64::from(buffer.dmabuf.format().modifier);
        {
            let _bound = renderer
                .bind(&mut buffer.dmabuf)
                .map_err(io::Error::other)?;
        }
        self.modifiers.retain(|candidate| *candidate == modifier);
        if self.modifiers.len() != 1 {
            return Err(io::Error::other("GPU export modifier selection failed"));
        }
        Ok((buffer, modifier))
    }
    pub fn allocate(&self, width: u32, height: u32) -> io::Result<ExportBuffer> {
        if !valid_size(width, height) {
            return Err(io::Error::other("invalid GPU export geometry"));
        }
        let device = &self.device;
        let api = &device.api;
        // SAFETY: live device, bounded dimensions, initialized nonempty modifier
        // array bounded to MAX_MODIFIERS, documented rendering usage.
        let raw = NonNull::new(unsafe {
            (api.create_bo)(
                device.raw.as_ptr(),
                width,
                height,
                Fourcc::Abgr8888 as u32,
                self.modifiers.as_ptr(),
                self.modifiers.len() as c_uint,
                GBM_BO_USE_RENDERING,
            )
        })
        .ok_or_else(|| io::Error::other("GBM allocation failed"))?;
        let bo = Bo {
            raw,
            device: device.clone(),
        };
        // SAFETY: inspect owned BO, only query plane 0 after checking count.
        let (modifier, offset, stride, fd) = unsafe {
            let raw = bo.raw.as_ptr();
            if (api.width)(raw) != width
                || (api.height)(raw) != height
                || (api.format)(raw) != Fourcc::Abgr8888 as u32
                || (api.plane_count)(raw) != 1
            {
                return Err(io::Error::other("unexpected GBM export geometry or format"));
            }
            let modifier = (api.modifier)(raw);
            let offset = (api.offset)(raw, 0);
            let stride = (api.stride)(raw, 0);
            if !self.modifiers.contains(&modifier) || !valid_layout(width, offset, stride) {
                return Err(io::Error::other("invalid GBM export plane metadata"));
            }
            let fd = (api.export_fd)(raw, 0);
            if fd < 0 {
                return Err(io::Error::other("GBM plane export failed"));
            }
            (modifier, offset, stride, OwnedFd::from_raw_fd(fd))
        };
        ensure_cloexec(&fd)?;
        let mut builder = Dmabuf::builder(
            (width as i32, height as i32),
            Fourcc::Abgr8888,
            Modifier::from(modifier),
            DmabufFlags::empty(),
        );
        if !builder.add_plane(fd, 0, offset, stride) {
            return Err(io::Error::other("GBM plane rejected"));
        }
        let dmabuf = builder
            .build()
            .ok_or_else(|| io::Error::other("GBM descriptor rejected"))?;
        Ok(ExportBuffer { dmabuf, _bo: bo })
    }
    /// Copy the complete existing private canvas into a free export allocation.
    /// Supply the proof of the latest damaged draw, even if the current pass
    /// has no damage. Never overwrite an in-flight allocation.
    pub fn copy(
        &self,
        renderer: &mut GlesRenderer,
        source: &GlesTarget<'_>,
        dest: &mut ExportBuffer,
        draw_sync: &CanvasFence,
    ) -> io::Result<Export> {
        let size = source.size();
        if renderer.egl_context().get_context_handle() != self.context
            || draw_sync.context != self.context
            || !Rc::ptr_eq(&self.device, &dest._bo.device)
            || dest.size() != (size.w as u32, size.h as u32)
        {
            return Err(io::Error::other("GPU export context/size mismatch"));
        }
        let display = renderer.egl_context().display().clone();
        renderer
            .with_context(|_| draw_sync.fence.wait(&display))
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        {
            let rect = Rectangle::from_size((size.w, size.h).into());
            let mut target = renderer.bind(&mut dest.dmabuf).map_err(io::Error::other)?;
            renderer
                .blit(source, &mut target, rect, rect, TextureFilter::Nearest)
                .map_err(io::Error::other)?;
        }
        // The earlier canvas fence cannot cover this final write.
        let fence = renderer
            .with_context(|gl| {
                // SAFETY: Smithay made this producer context current. A
                // reported error is never cleared and ignored.
                if unsafe { gl.GetError() } != smithay::backend::renderer::gles::ffi::NO_ERROR {
                    return Err(io::Error::other("GPU copy context reported an error"));
                }
                let fence = EGLFence::create(&display).map_err(io::Error::other)?;
                if !fence.is_native() {
                    return Err(io::Error::other("post-copy native fence unavailable"));
                }
                // SAFETY: Smithay made the live producer context current.
                unsafe {
                    gl.Flush();
                    if gl.GetError() != smithay::backend::renderer::gles::ffi::NO_ERROR {
                        return Err(io::Error::other("GPU export flush failed"));
                    }
                }
                fence.export().map_err(io::Error::other)
            })
            .map_err(io::Error::other)??;
        ensure_cloexec(&fence)?;
        crate::sync_file_status(fence.as_fd())?;
        let plane = dest
            .dmabuf
            .handles()
            .next()
            .ok_or_else(|| io::Error::other("GBM plane missing"))?
            .try_clone_to_owned()?;
        ensure_cloexec(&plane)?;
        Ok(Export {
            device_id: self.device_id,
            width: size.w as u32,
            height: size.h as u32,
            modifier: u64::from(dest.dmabuf.format().modifier),
            stride: dest
                .dmabuf
                .strides()
                .next()
                .ok_or_else(|| io::Error::other("GBM pitch missing"))?,
            offset: dest
                .dmabuf
                .offsets()
                .next()
                .ok_or_else(|| io::Error::other("GBM offset missing"))?,
            plane,
            fence,
        })
    }
}
fn valid_size(w: u32, h: u32) -> bool {
    (1..=8192).contains(&w) && (1..=8192).contains(&h) && u64::from(w) * u64::from(h) <= 16_777_216
}
fn valid_layout(w: u32, offset: u32, stride: u32) -> bool {
    stride >= w.saturating_mul(4) && stride <= i32::MAX as u32 && offset <= i32::MAX as u32
}
fn ensure_cloexec(fd: &OwnedFd) -> io::Result<()> {
    use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};
    let flags = fcntl_getfd(fd)?;
    if !flags.contains(FdFlags::CLOEXEC) {
        fcntl_setfd(fd, flags | FdFlags::CLOEXEC)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_bounds() {
        assert!(valid_size(8192, 2048));
        assert!(!valid_size(8192, 2049));
        assert!(!valid_size(0, 1));
        assert!(!valid_size(u32::MAX, 1));
        assert!(valid_layout(257, 0, 1152));
        assert!(!valid_layout(257, 0, 1027));
        assert!(!valid_layout(257, u32::MAX, 1152));
        assert!(!valid_layout(257, 0, u32::MAX));
    }
}
