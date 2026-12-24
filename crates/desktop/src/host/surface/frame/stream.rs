//! One rectangular texture per live browser pane, recycled on the Iced device.
use iced::{
    Rectangle, Renderer, Size,
    advanced::graphics::color,
    wgpu,
    widget::{
        image::Handle,
        shader::{Pipeline, Primitive, Viewport},
    },
};
use iced_renderer::{fallback, wgpu::primitive::Renderer as _};
use std::{
    fmt,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Default)]
pub(crate) struct Slot(Mutex<Option<Texture>>);

struct Texture {
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    id: Option<iced::advanced::image::Id>,
    size: Size<u32>,
    image: wgpu::Texture,
    params: wgpu::Buffer,
    written_params: Option<[u8; 32]>,
    bind: wgpu::BindGroup,
}

#[derive(Clone)]
pub(crate) struct StreamFrame {
    handle: Handle,
    slot: Arc<Slot>,
    ticket: u64,
    status: Arc<AtomicU8>,
}

impl fmt::Debug for StreamFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamFrame")
            .field("ticket", &self.ticket)
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

impl StreamFrame {
    pub(crate) fn new(handle: Handle, slot: Arc<Slot>, ticket: u64) -> Self {
        Self {
            handle,
            slot,
            ticket,
            status: Arc::new(AtomicU8::new(0)),
        }
    }

    pub(crate) fn handle(&self) -> &Handle {
        &self.handle
    }
    pub(crate) fn ticket(&self) -> u64 {
        self.ticket
    }
    pub(crate) fn size(&self) -> Size<u32> {
        match self.handle {
            Handle::Rgba { width, height, .. } => Size::new(width, height),
            _ => Size::new(0, 0),
        }
    }

    pub(crate) fn status(&self) -> Option<bool> {
        match self.status.load(Ordering::Acquire) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    pub(crate) fn draw(
        &self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        clip: Rectangle,
        opacity: f32,
        upload_only: bool,
    ) {
        let fallback::Renderer::Primary(renderer) = renderer else {
            // Detect Iced's actual renderer. A requested GPU backend is not a
            // guarantee that a compositor successfully initialized it.
            self.status.store(2, Ordering::Release);
            return;
        };
        let Some(visible) = bounds.intersection(&clip) else {
            return;
        };
        if bounds.width <= 0. || bounds.height <= 0. {
            return;
        }
        let params = [
            (visible.x - bounds.x) / bounds.width,
            (visible.y - bounds.y) / bounds.height,
            visible.width / bounds.width,
            visible.height / bounds.height,
            opacity,
            0.,
            0.,
            0.,
        ];
        renderer.draw_primitive(
            visible,
            Quad {
                frame: self.clone(),
                params,
                upload_only,
            },
        );
    }
}

#[derive(Debug)]
struct Quad {
    frame: StreamFrame,
    params: [f32; 8],
    upload_only: bool,
}

#[derive(Default)]
struct LiveSlots(Vec<Weak<Slot>>);

impl LiveSlots {
    fn remember(&mut self, slot: &Arc<Slot>) {
        self.prune();
        let weak = Arc::downgrade(slot);
        if !self.0.iter().any(|seen| seen.ptr_eq(&weak)) {
            self.0.push(weak);
        }
    }

    fn prune(&mut self) {
        self.0.retain(|slot| slot.strong_count() != 0);
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

struct QuadPipeline {
    format: wgpu::TextureFormat,
    resources: Option<Resources>,
    live: LiveSlots,
}

impl Pipeline for QuadPipeline {
    fn new(_: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            resources: None,
            live: LiveSlots::default(),
        }
    }

    fn trim(&mut self) {
        // Iced retains the type's pipeline for its own lifetime. Release the
        // browser's shader, sampler and layout when the last frame's slot is
        // gone. A frozen backdrop and both sides of a transition keep their
        // slots alive, so temporary concealment does not recreate resources.
        self.live.prune();
        if self.live.is_empty() {
            self.resources = None;
        }
    }
}

impl QuadPipeline {
    fn resources(&mut self, device: &wgpu::Device, slot: &Arc<Slot>) -> &Resources {
        self.live.remember(slot);
        if self
            .resources
            .as_ref()
            .is_none_or(|resources| resources.device != *device)
        {
            self.resources = Some(Resources::new(device, self.format));
        }
        self.resources
            .as_ref()
            .expect("initialized stream pipeline")
    }
}

struct Resources {
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    render: wgpu::RenderPipeline,
}

impl Resources {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("browser stream bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("browser stream pipeline layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("browser stream shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("stream.wgsl").into()),
        });
        let render = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("browser stream pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        Self {
            device: device.clone(),
            layout,
            sampler,
            render,
        }
    }
}

impl Primitive for Quad {
    type Pipeline = QuadPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let Handle::Rgba {
            width,
            height,
            pixels,
            id,
        } = &self.frame.handle
        else {
            self.frame.status.store(2, Ordering::Release);
            return;
        };
        let size = Size::new(*width, *height);
        let max = device.limits().max_texture_dimension_2d;
        if *width == 0
            || *height == 0
            || *width > max
            || *height > max
            || u64::from(*width) * u64::from(*height) * 4 != pixels.len() as u64
        {
            self.frame.status.store(2, Ordering::Release);
            return;
        }
        let pipeline = pipeline.resources(device, &self.frame.slot);
        let Ok(mut texture) = self.frame.slot.0.lock() else {
            self.frame.status.store(2, Ordering::Release);
            return;
        };
        let extent = wgpu::Extent3d {
            width: *width,
            height: *height,
            depth_or_array_layers: 1,
        };
        if texture.as_ref().is_none_or(|texture| {
            texture.size != size || texture.device != *device || texture.layout != pipeline.layout
        }) {
            let image = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("browser stream image"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if color::GAMMA_CORRECTION {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                } else {
                    wgpu::TextureFormat::Rgba8Unorm
                },
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = image.create_view(&wgpu::TextureViewDescriptor::default());
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("browser stream geometry"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("browser stream texture"),
                layout: &pipeline.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                ],
            });
            *texture = Some(Texture {
                device: device.clone(),
                layout: pipeline.layout.clone(),
                id: None,
                size,
                image,
                params,
                written_params: None,
                bind,
            });
        }
        let texture = texture.as_mut().expect("initialized texture");
        if texture.id != Some(*id) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture.image,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(*width * 4),
                    rows_per_image: Some(*height),
                },
                extent,
            );
            texture.id = Some(*id);
        }
        let params = snapped_params(self.params, *bounds, viewport.scale_factor());
        let mut bytes = [0; 32];
        for (value, chunk) in params.iter().zip(bytes.as_chunks_mut::<4>().0) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        if texture.written_params != Some(bytes) {
            queue.write_buffer(&texture.params, 0, &bytes);
            texture.written_params = Some(bytes);
        }
        self.frame.status.store(1, Ordering::Release);
    }

    fn draw(&self, pipeline: &Self::Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !self.upload_only
            && self.frame.status() == Some(true)
            && let Some(resources) = &pipeline.resources
            && let Ok(slot) = self.frame.slot.0.lock()
            && let Some(texture) = slot
                .as_ref()
                .filter(|texture| texture.id == Some(self.frame.handle.id()))
        {
            pass.set_pipeline(&resources.render);
            pass.set_bind_group(0, &texture.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}

/// Match Iced's ordinary image pipeline: sample the same UV range over the
/// snapped physical rectangle. Custom primitives use a fractional viewport;
/// compensate in the UV transform to avoid resampling a one-to-one frame.
fn snapped_params(mut params: [f32; 8], bounds: Rectangle, scale: f32) -> [f32; 8] {
    for (axis, (origin, size)) in [(bounds.x, bounds.width), (bounds.y, bounds.height)]
        .into_iter()
        .enumerate()
    {
        let origin = origin * scale;
        let size = size * scale;
        let left = origin.round();
        let snapped_size = (origin + size).round() - left;
        if snapped_size >= 1. && snapped_size.is_finite() {
            let uv_scale = params[axis + 2];
            params[axis] += (origin - left) / snapped_size * uv_scale;
            params[axis + 2] = size / snapped_size * uv_scale;
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapped_texture_samples_pixel_centers_at_fractional_scale() {
        let params = [0., 0., 1., 1., 1., 0., 0., 0.];
        let bounds = Rectangle {
            x: 0.2,
            y: 0.2,
            width: 8.0,
            height: 8.0,
        };
        let scale = 1.5;
        let result = snapped_params(params, bounds, scale);
        // Physical x=0.3 and width=12. Pixel center x=0.5 must sample
        // the center of texel 0, as the standard image renderer snaps.
        let sample = result[0] + (0.5 - bounds.x * scale) / (bounds.width * scale) * result[2];
        assert!((sample - 0.5 / 12.).abs() < 1e-6);
        assert_eq!(
            snapped_params(
                params,
                Rectangle {
                    x: 0.,
                    y: 0.,
                    width: 8.,
                    height: 8.
                },
                1.
            ),
            params
        );
    }

    #[test]
    fn live_slots_do_not_keep_frames_alive_or_duplicate_slots() {
        let mut live = LiveSlots::default();
        let first = Arc::new(Slot::default());
        let target = Arc::new(Slot::default());
        live.remember(&first);
        live.remember(&first);
        live.remember(&target);
        assert_eq!(live.0.len(), 2);
        assert_eq!(Arc::strong_count(&first), 1);
        drop(target);
        live.prune();
        assert_eq!(live.0.len(), 1);
        assert!(!live.is_empty());
        drop(first);
        live.prune();
        assert!(live.is_empty());
    }
}
