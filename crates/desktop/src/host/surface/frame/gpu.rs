//! Safe renderer-side adapter for the two native DMA-BUF consumers.
use super::Slot;
use crate::host::controller::InFlightFrame;
use iced::wgpu;
use radiance_desktop::browser_bridge::{DmabufCaps, DmabufFrame};
use radiance_gpu_context::{consumer as gl, vulkan_consumer as vk};
use std::{io, os::fd::AsFd, sync::Arc, time::Duration};

pub(super) enum Consumer {
    Gl(gl::Consumer),
    Vulkan(vk::Consumer),
}

pub(super) enum Target {
    Gl(gl::Target),
    Vulkan(vk::Target),
}

pub(super) enum Completion {
    Gl(gl::Completion),
    Vulkan(vk::Completion),
}

impl Consumer {
    pub(super) fn probe(device: &wgpu::Device) -> Option<Self> {
        vk::Consumer::probe(device)
            .map(Self::Vulkan)
            .or_else(|_| gl::Consumer::probe(device).map(Self::Gl))
            .ok()
    }

    pub(super) fn caps(&self) -> DmabufCaps {
        match self {
            Self::Gl(c) => DmabufCaps {
                device_id: c.caps().device_id,
                modifiers: c.caps().modifiers.clone(),
            },
            Self::Vulkan(c) => DmabufCaps {
                device_id: c.caps().device_id,
                modifiers: c.caps().modifiers.clone(),
            },
        }
    }

    pub(super) fn matches_device(&self, device: &wgpu::Device) -> bool {
        match self {
            Self::Gl(c) => c.matches_device(device),
            Self::Vulkan(c) => c.matches_device(device),
        }
    }

    pub(super) fn create_target(&self, queue: &wgpu::Queue, size: [u32; 2]) -> io::Result<Target> {
        match self {
            Self::Gl(c) => c.create_target(queue, size).map(Target::Gl),
            Self::Vulkan(c) => c.create_target(queue, size).map(Target::Vulkan),
        }
    }

    pub(super) fn copy(
        &self,
        target: &mut Target,
        frame: &DmabufFrame,
    ) -> io::Result<Option<Completion>> {
        let fds = frame
            .fds
            .as_ref()
            .ok_or_else(|| io::Error::other("missing GPU frame descriptors"))?;
        let meta = frame.meta;
        match (self, target) {
            (Self::Gl(c), Target::Gl(t)) => c
                .copy(
                    t,
                    gl::Source {
                        device_id: meta.device_id,
                        width: meta.width,
                        height: meta.height,
                        modifier: meta.modifier,
                        stride: meta.stride,
                        offset: meta.offset,
                        plane: fds.plane.as_fd(),
                        ready: fds.ready.as_fd(),
                    },
                )
                .map(|out| match out {
                    gl::CopyOutcome::AwaitSource => None,
                    gl::CopyOutcome::Submitted(completion) => Some(Completion::Gl(completion)),
                }),
            (Self::Vulkan(c), Target::Vulkan(t)) => c
                .copy(
                    t,
                    vk::Source {
                        device_id: meta.device_id,
                        width: meta.width,
                        height: meta.height,
                        modifier: meta.modifier,
                        stride: meta.stride,
                        offset: meta.offset,
                        plane: fds.plane.as_fd(),
                        ready: fds.ready.as_fd(),
                    },
                )
                .map(|out| match out {
                    vk::CopyOutcome::AwaitSource => None,
                    vk::CopyOutcome::Submitted(completion) => Some(Completion::Vulkan(completion)),
                }),
            _ => Err(io::Error::other(
                "direct texture belongs to another renderer",
            )),
        }
    }
}

impl Target {
    pub(super) fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Gl(t) => t.texture(),
            Self::Vulkan(t) => t.texture(),
        }
    }
}

/// A private destination and exact source lease live until positive native
/// completion. Timeout/uncertainty abandons, never acknowledges, the source.
pub(crate) struct Work {
    pub(super) lease: InFlightFrame,
    pub(super) completion: Completion,
    pub(super) _destination: Arc<Slot>,
}

impl Work {
    pub(crate) fn wait(self) -> bool {
        let Self {
            lease,
            completion,
            _destination,
        } = self;
        let timeout = Duration::from_secs(3);
        let complete = match completion {
            Completion::Gl(c) => c.wait(timeout),
            Completion::Vulkan(c) => c.wait(timeout),
        }
        .is_ok();
        if complete {
            lease.complete();
        }
        complete
    }
}
