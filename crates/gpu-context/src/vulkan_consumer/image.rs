use super::*;
use std::os::fd::{AsRawFd, IntoRawFd};
fn properties(native: &Native, modifier: u64) -> Result<vk::ImageFormatProperties> {
    let mut ext = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(DMA);
    let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(FORMAT)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC)
        .push_next(&mut ext)
        .push_next(&mut drm);
    let mut foreign = vk::ExternalImageFormatProperties::default();
    let mut props = vk::ImageFormatProperties2::default().push_next(&mut foreign);
    // SAFETY: valid immutable physical device and supported feature-query chain.
    unsafe {
        native
            .instance
            .get_physical_device_image_format_properties2(native.phys, &info, &mut props)
    }?;
    let limits = props.image_format_properties;
    if !foreign
        .external_memory_properties
        .external_memory_features
        .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
    {
        return Err(Error::Invalid("modifier not importable"));
    }
    Ok(limits)
}
pub(super) fn modifiers(native: &Native) -> Result<Vec<u64>> {
    let mut count = vk::DrmFormatModifierPropertiesListEXT::default();
    unsafe {
        native.instance.get_physical_device_format_properties2(
            native.phys,
            FORMAT,
            &mut vk::FormatProperties2::default().push_next(&mut count),
        )
    };
    if !(1..=512).contains(&count.drm_format_modifier_count) {
        return Err(Error::Invalid("unbounded/empty modifier list"));
    }
    let mut list = vec![
        vk::DrmFormatModifierPropertiesEXT::default();
        count.drm_format_modifier_count as usize
    ];
    let mut data =
        vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut list);
    unsafe {
        native.instance.get_physical_device_format_properties2(
            native.phys,
            FORMAT,
            &mut vk::FormatProperties2::default().push_next(&mut data),
        )
    };
    let n = data.drm_format_modifier_count as usize;
    if n > list.len() {
        return Err(Error::Invalid("changing modifier list"));
    }
    Ok(list[..n]
        .iter()
        .filter(|l| {
            l.drm_format_modifier != 0x00ff_ffff_ffff_ffff
                && l.drm_format_modifier_plane_count == 1
                && l.drm_format_modifier_tiling_features
                    .contains(vk::FormatFeatureFlags::TRANSFER_SRC)
                && properties(native, l.drm_format_modifier).is_ok()
        })
        .map(|l| l.drm_format_modifier)
        .collect())
}
pub(super) fn import(c: &Context, g: Plane, fd: OwnedFd) -> Result<Imported> {
    let n = &c.0;
    if n.node != g.node
        || g.width == 0
        || g.height == 0
        || g.width > c.1.limits().max_texture_dimension_2d
        || g.height > c.1.limits().max_texture_dimension_2d
        || g.stride
            < g.width
                .checked_mul(4)
                .ok_or(Error::Invalid("row overflow"))?
        || !modifiers(n)?.contains(&g.modifier)
    {
        return Err(Error::Invalid("incompatible frame"));
    }
    let caps = properties(n, g.modifier)?;
    if g.width > caps.max_extent.width || g.height > caps.max_extent.height {
        return Err(Error::Invalid("geometry exceeds modifier limit"));
    }
    let len = fence::verify_dmabuf(&fd)?;
    if u64::from(g.offset) >= len
        || g.modifier == 0
            && u64::from(g.offset)
                + (u64::from(g.height) - 1) * u64::from(g.stride)
                + u64::from(g.width) * 4
                > len
    {
        return Err(Error::Invalid("plane outside allocation"));
    }
    let plane = [vk::SubresourceLayout::default()
        .offset(g.offset.into())
        .row_pitch(g.stride.into())];
    let mut m = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(g.modifier)
        .plane_layouts(&plane);
    let mut e = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMA);
    let ci = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(vk::Extent3D {
            width: g.width,
            height: g.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut m)
        .push_next(&mut e);
    // SAFETY: Vulkan does not own incoming fd until allocation succeeds. Null handles in the
    // partially constructed RAII owner are legal to destroy on each failed intermediate step.
    // Keep the cached plane private across concurrent helper process launches.
    let retained = rustix::io::fcntl_dupfd_cloexec(&fd, 0)?;
    let image = unsafe { n.ash.create_image(&ci, None) }?;
    let mut s = Imported {
        ctx: n.clone(),
        image,
        memory: vk::DeviceMemory::null(),
        _plane: retained,
    };
    let req = unsafe { n.ash.get_image_memory_requirements(image) };
    if len < req.size || len > 256 * 1024 * 1024 {
        return Err(Error::Invalid(
            "DMA-BUF extent exceeds budget or is below the Vulkan requirement",
        ));
    }
    let mut fp = vk::MemoryFdPropertiesKHR::default();
    unsafe {
        n.memfd
            .get_memory_fd_properties(DMA, fd.as_raw_fd(), &mut fp)
    }?;
    let bits = fp.memory_type_bits & req.memory_type_bits;
    if bits == 0 {
        return Err(Error::Invalid("no common memory type"));
    }
    let mut ded = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let mut im = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(DMA)
        .fd(fd.as_raw_fd());
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(req.size)
        .memory_type_index(bits.trailing_zeros())
        .push_next(&mut im)
        .push_next(&mut ded);
    s.memory = unsafe { n.ash.allocate_memory(&alloc, None) }?;
    let _ = fd.into_raw_fd();
    unsafe { n.ash.bind_image_memory(image, s.memory, 0) }?;
    Ok(s)
}
