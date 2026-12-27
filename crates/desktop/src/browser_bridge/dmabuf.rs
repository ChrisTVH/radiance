//! Explicit one-plane AB24 frame transport. Descriptor numbers never enter JSON.
use serde::{Deserialize, Serialize};
use std::os::fd::OwnedFd;

const MAX_MODIFIERS: usize = 64;
// DRM_FORMAT_MOD_INVALID is not an explicit layout contract.
const INVALID_MODIFIER: u64 = (1u64 << 56) - 1;

fn valid_id(value: u64) -> bool {
    value != 0 && value != u64::MAX
}

fn explicit_modifier(modifier: u64) -> bool {
    modifier != INVALID_MODIFIER && modifier != u64::MAX
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DmabufCaps {
    pub device_id: u64,
    pub modifiers: Vec<u64>,
}

impl DmabufCaps {
    pub fn valid(&self) -> bool {
        valid_id(self.device_id)
            && !self.modifiers.is_empty()
            && self.modifiers.len() <= MAX_MODIFIERS
            && self.modifiers.iter().enumerate().all(|(index, modifier)| {
                explicit_modifier(*modifier) && !self.modifiers[..index].contains(modifier)
            })
    }

    pub fn accepts(&self, meta: DmabufMeta) -> bool {
        self.valid()
            && meta.valid()
            && self.device_id == meta.device_id
            && self.modifiers.contains(&meta.modifier)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameTransport {
    Rgba,
    Dmabuf(DmabufCaps),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameTransportOffer {
    pub request: u64,
    pub mode: FrameTransport,
}

impl FrameTransportOffer {
    pub fn valid(&self) -> bool {
        valid_id(self.request)
            && match &self.mode {
                FrameTransport::Rgba => true,
                FrameTransport::Dmabuf(caps) => caps.valid(),
            }
    }

    pub fn valid_reply(&self) -> bool {
        self.valid()
            && match &self.mode {
                FrameTransport::Rgba => true,
                FrameTransport::Dmabuf(caps) => caps.modifiers.len() == 1,
            }
    }

    /// A producer can decline GPU transport or select exactly one of the
    /// consumer's real explicitly supported modifiers on the same device.
    pub fn accepts_reply(&self, reply: &Self) -> bool {
        self.valid()
            && reply.valid_reply()
            && self.request == reply.request
            && match (&self.mode, &reply.mode) {
                (_, FrameTransport::Rgba) => true,
                (FrameTransport::Dmabuf(offered), FrameTransport::Dmabuf(selected)) => {
                    offered.device_id == selected.device_id
                        && offered.modifiers.contains(&selected.modifiers[0])
                }
                _ => false,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DmabufMeta {
    pub generation: u64,
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub device_id: u64,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
}

impl DmabufMeta {
    pub fn valid(self) -> bool {
        // Native importers must additionally verify the actual descriptors,
        // driver/modifier support and physical allocation before GPU access.
        valid_id(self.generation)
            && valid_id(self.seq)
            && valid_id(self.device_id)
            && explicit_modifier(self.modifier)
            && (1..=8192).contains(&self.width)
            && (1..=8192).contains(&self.height)
            && u64::from(self.width) * u64::from(self.height) <= 16_777_216
            && self.stride >= self.width * 4
            && i32::try_from(self.stride).is_ok()
            && i32::try_from(self.offset).is_ok()
    }
}

pub struct DmabufFds {
    pub plane: OwnedFd,
    pub ready: OwnedFd,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DmabufFrame {
    pub meta: DmabufMeta,
    /// Populated only by a verified SCM_RIGHTS packet or local producer.
    #[serde(skip)]
    pub fds: Option<DmabufFds>,
}
