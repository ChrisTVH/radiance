//! Candidate read-only native ingress. Device selection, UX, protocol and fallback
//! remain outside this module. Scope: one plane, explicit AB24, complete RGBA frames.
mod fence;
mod image;
use crate::sync_file;
mod transfer;
use ash::vk;
use std::{fmt, os::fd::OwnedFd, sync::Arc};
pub use sync_file::FenceStatus;
pub use transfer::{Caps, Completion, Consumer, CopyOutcome, Source, Target};
type Vk = wgpu::hal::api::Vulkan;
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
enum Error {
    Invalid(&'static str),
    Vulkan(vk::Result),
    Os(rustix::io::Errno),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) => f.write_str(m),
            Self::Vulkan(e) => write!(f, "Vulkan: {e}"),
            Self::Os(e) => write!(f, "descriptor: {e}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<vk::Result> for Error {
    fn from(e: vk::Result) -> Self {
        Self::Vulkan(e)
    }
}
impl From<rustix::io::Errno> for Error {
    fn from(e: rustix::io::Errno) -> Self {
        Self::Os(e)
    }
}
const EXT: [&std::ffi::CStr; 5] = [
    c"VK_KHR_external_memory_fd",
    c"VK_EXT_external_memory_dma_buf",
    c"VK_EXT_image_drm_format_modifier",
    c"VK_EXT_queue_family_foreign",
    c"VK_KHR_external_semaphore_fd",
];
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const DMA: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
const SYNC: vk::ExternalSemaphoreHandleTypeFlags = vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD;
struct Native {
    ash: ash::Device,
    instance: ash::Instance,
    phys: vk::PhysicalDevice,
    family: u32,
    memfd: ash::khr::external_memory_fd::Device,
    semfd: ash::khr::external_semaphore_fd::Device,
    node: u64,
}
#[derive(Clone)]
struct Context(Arc<Native>, wgpu::Device);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plane {
    pub node: u64,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
    pub width: u32,
    pub height: u32,
}
struct Imported {
    ctx: Arc<Native>,
    image: vk::Image,
    memory: vk::DeviceMemory,
    _plane: OwnedFd,
}
impl Drop for Imported {
    fn drop(&mut self) {
        // SAFETY: only our import owns these handles; transfer callback keeps this Imported alive in flight.
        unsafe {
            self.ctx.ash.destroy_image(self.image, None);
            self.ctx.ash.free_memory(self.memory, None);
        }
    }
}
impl Context {
    pub fn new(device: &wgpu::Device) -> Result<Self> {
        // SAFETY: no borrowed HAL resource is modified or destroyed, raw function tables are only used
        // with the live logical device. Context/Target own WGPU; callback resources only hold
        // native dispatch and are destroyed while WGPU maintains the queue (or drops it).
        let (ash, instance, phys, family) = unsafe {
            let h = device.as_hal::<Vk>().ok_or(Error::Invalid("not Vulkan"))?;
            if EXT
                .iter()
                .any(|e| !h.enabled_device_extensions().contains(e))
            {
                return Err(Error::Invalid("different device or disabled extension"));
            }
            (
                h.raw_device().clone(),
                h.shared_instance().raw_instance().clone(),
                h.raw_physical_device(),
                h.queue_family_index(),
            )
        };
        // Physical-device properties query (not a VkDevice command).
        let ext = unsafe { instance.enumerate_device_extension_properties(phys) }?;
        if !ext
            .iter()
            .any(|e| e.extension_name_as_c_str().ok() == Some(c"VK_EXT_physical_device_drm"))
        {
            return Err(Error::Invalid("no physical-device DRM properties"));
        }
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
        // SAFETY: valid physical device and query chains, no device mutation.
        unsafe {
            instance.get_physical_device_properties2(phys, &mut props);
        }
        if props.properties.device_type == vk::PhysicalDeviceType::CPU
            || drm.has_render == 0
            || drm.render_major != 226
            || drm.render_minor < 128
        {
            return Err(Error::Invalid("unverified render node"));
        }
        let node = rustix::fs::makedev(
            drm.render_major as u32,
            drm.render_minor
                .try_into()
                .map_err(|_| Error::Invalid("render minor out of range"))?,
        );
        let mut sp = vk::ExternalSemaphoreProperties::default();
        unsafe {
            instance.get_physical_device_external_semaphore_properties(
                phys,
                &vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(SYNC),
                &mut sp,
            );
        }
        if !sp.external_semaphore_features.contains(
            vk::ExternalSemaphoreFeatureFlags::IMPORTABLE
                | vk::ExternalSemaphoreFeatureFlags::EXPORTABLE,
        ) {
            return Err(Error::Invalid("SYNC_FD not importable/exportable"));
        }
        let memfd = ash::khr::external_memory_fd::Device::new(&instance, &ash);
        let semfd = ash::khr::external_semaphore_fd::Device::new(&instance, &ash);
        Ok(Self(
            Arc::new(Native {
                ash,
                instance,
                phys,
                family,
                memfd,
                semfd,
                node,
            }),
            device.clone(),
        ))
    }
    pub fn node(&self) -> u64 {
        self.0.node
    }
    pub fn import(&self, plane: Plane, fd: OwnedFd) -> Result<Arc<Imported>> {
        image::import(self, plane, fd).map(Arc::new)
    }
    /// Lists explicit importable, one-plane modifiers; the producer must intersect with
    /// its actual EGL renderable set. A specific geometry is rechecked on import.
    pub fn modifiers(&self) -> Result<Vec<u64>> {
        image::modifiers(&self.0)
    }
}
