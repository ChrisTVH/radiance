//! Create a dedicated surfaceless GLES renderer on the calling thread.
use smithay::backend::{
    egl::{EGLContext, EGLDevice, EGLDisplay},
    renderer::gles::{Capability, GlesRenderer, ffi},
};
use std::{
    ffi::CStr,
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};

pub struct Context {
    pub renderer: GlesRenderer,
    pub device_id: u64,
    pub max_renderbuffer_size: i32,
    pub max_texture_size: i32,
}

/// Only accept DRM render nodes; never initialize a display using an arbitrary
/// device path, a card/control node, or a software EGL device.
pub(super) fn render_node(path: &Path) -> io::Result<u64> {
    let path = path.canonicalize()?;
    let minor = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("renderD"))
        .and_then(|suffix| suffix.parse::<u32>().ok())
        .filter(|minor| *minor >= 128);
    let meta = fs::metadata(&path)?;
    if path.parent() != Some(Path::new("/dev/dri"))
        || !meta.file_type().is_char_device()
        || rustix::fs::major(meta.rdev()) != 226
        || minor != Some(rustix::fs::minor(meta.rdev()))
    {
        return Err(io::Error::other("EGL device is not a DRM render node"));
    }
    Ok(meta.rdev())
}

pub(crate) fn hardware_renderer(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.trim().is_empty()
        && ![
            "llvmpipe",
            "softpipe",
            "swrast",
            "swiftshader",
            "software rasterizer",
        ]
        .iter()
        .any(|label| name.contains(label))
}

fn has_egl_image_import(extensions: &[u8]) -> bool {
    extensions
        .split(|byte| byte.is_ascii_whitespace())
        .any(|extension| extension == b"GL_OES_EGL_image")
}

fn open_device(device: EGLDevice, device_id: u64) -> io::Result<Context> {
    // SAFETY: this live EGLDevice came from the EGL implementation's own
    // enumeration; EGLDisplay owns the display and its lifetime.
    let display = unsafe { EGLDisplay::new(device) }.map_err(io::Error::other)?;
    let actual = EGLDevice::device_for_display(&display).map_err(io::Error::other)?;
    if actual.is_software()
        || render_node(&actual.render_device_path().map_err(io::Error::other)?)? != device_id
    {
        return Err(io::Error::other("EGL selected a different render device"));
    }
    let context = EGLContext::new(&display).map_err(io::Error::other)?;
    // SAFETY: the fresh context has no shared renderer state; this function and
    // the resulting non-Send renderer run only on the compositor thread.
    let mut renderer = unsafe { GlesRenderer::new(context) }.map_err(io::Error::other)?;
    // Smithay's GLES framebuffer export uses GLES 3 pixel-pack buffers,
    // ReadBuffer and MapBufferRange. Its Blit capability requires GLES 3.
    if !renderer.capabilities().contains(&Capability::Blit) {
        return Err(io::Error::other(
            "EGL renderer lacks GLES 3 framebuffer export",
        ));
    }
    // Reject this candidate rather than preventing selection of another
    // enumerated device with DMA-BUF texture import support.
    if renderer
        .egl_context()
        .dmabuf_texture_formats()
        .iter()
        .next()
        .is_none()
    {
        return Err(io::Error::other(
            "EGL renderer lacks DMA-BUF texture formats",
        ));
    }
    let (hardware, image_import, max_renderbuffer_size, max_texture_size) = renderer
        .with_context(|gl| {
            let (mut target_limit, mut texture_limit) = (0, 0);
            // SAFETY: Smithay makes the live context current for this closure.
            // These standard GL queries each write one GLint to a valid
            // stack allocation.
            let (name, extensions) = unsafe {
                gl.GetIntegerv(ffi::MAX_RENDERBUFFER_SIZE, &mut target_limit);
                gl.GetIntegerv(ffi::MAX_TEXTURE_SIZE, &mut texture_limit);
                (gl.GetString(ffi::RENDERER), gl.GetString(ffi::EXTENSIONS))
            };
            if name.is_null() || extensions.is_null() {
                return (false, false, target_limit, texture_limit);
            }
            // SAFETY: GL guarantees nul-terminated strings for both successful
            // queries; the strings are consumed before leaving this context.
            let name = unsafe { CStr::from_ptr(name.cast()) }.to_string_lossy();
            let extensions = unsafe { CStr::from_ptr(extensions.cast()) }.to_bytes();
            (
                hardware_renderer(&name),
                has_egl_image_import(extensions),
                target_limit,
                texture_limit,
            )
        })
        .map_err(io::Error::other)?;
    if !hardware || !image_import || max_renderbuffer_size <= 0 || max_texture_size <= 0 {
        return Err(io::Error::other("EGL has no usable hardware renderer"));
    }
    Ok(Context {
        renderer,
        device_id,
        max_renderbuffer_size,
        max_texture_size,
    })
}

pub fn open() -> io::Result<Context> {
    for device in EGLDevice::enumerate().map_err(io::Error::other)? {
        if device.is_software() {
            continue;
        }
        if let Ok(path) = device.render_device_path()
            && let Ok(device_id) = render_node(&path)
            && let Ok(context) = open_device(device, device_id)
        {
            return Ok(context);
        }
    }
    Err(io::Error::other("no usable hardware EGL render device"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn software_implementations_are_not_hardware() {
        for name in [
            "",
            "  ",
            "llvmpipe (LLVM)",
            "softpipe",
            "Google SwiftShader",
            "software rasterizer",
            "swrast",
        ] {
            assert!(!hardware_renderer(name));
        }
        assert!(hardware_renderer("Mesa Intel(R) HD Graphics 520 (SKL GT2)"));
    }

    #[test]
    fn rejects_non_render_devices() {
        assert!(render_node(Path::new("/dev/null")).is_err());
        assert!(render_node(&std::env::current_exe().unwrap()).is_err());
    }

    #[test]
    fn requires_exact_egl_image_import_extension() {
        assert!(!has_egl_image_import(b""));
        assert!(!has_egl_image_import(b"GL_OES_EGL_image_external"));
        assert!(!has_egl_image_import(b"GL_EXT_EGL_image_storage"));
        assert!(has_egl_image_import(
            b"GL_EXT_texture_format_BGRA8888 GL_OES_EGL_image GL_OES_EGL_image_external"
        ));
    }
}
