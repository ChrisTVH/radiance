//! One connection's optional, explicitly negotiated direct-frame transport.
#[cfg(any(feature = "browser-gpu", test))]
use radiance_desktop::browser_bridge::DmabufMeta;
use radiance_desktop::browser_bridge::{DmabufCaps, FrameTransport, FrameTransportOffer};

#[derive(Default)]
pub(super) struct FrameTransportState {
    serial: u64,
    offer: Option<FrameTransportOffer>,
    selected: Option<DmabufCaps>,
    acknowledged: Option<FrameTransportOffer>,
    disabled: bool,
}

impl FrameTransportState {
    #[cfg(any(feature = "browser-gpu", test))]
    pub(super) fn offer(&mut self, caps: DmabufCaps) -> Option<FrameTransportOffer> {
        if self.disabled || self.offer.is_some() || !caps.valid() {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        let offer = FrameTransportOffer {
            request: self.serial,
            mode: FrameTransport::Dmabuf(caps),
        };
        self.offer = Some(offer.clone());
        Some(offer)
    }

    /// Some(true) is the first accepted direct negotiation and requires a
    /// fresh generation: an older FrameAvailable notification may already
    /// have consumed/dropped the first direct frame before Ready arrived.
    pub(super) fn reply(&mut self, reply: FrameTransportOffer) -> Option<bool> {
        let offer = self.offer.as_ref()?;
        if !offer.accepts_reply(&reply) {
            return (reply.request < self.serial).then_some(false);
        }
        if let Some(previous) = &self.acknowledged {
            return (previous == &reply).then_some(false);
        }
        self.acknowledged = Some(reply.clone());
        match reply.mode {
            FrameTransport::Rgba => {
                self.selected = None;
                self.disabled = true;
                Some(false)
            }
            FrameTransport::Dmabuf(caps) if !self.disabled => {
                self.selected = Some(caps);
                Some(true)
            }
            FrameTransport::Dmabuf(_) => None,
        }
    }

    #[cfg(any(feature = "browser-gpu", test))]
    pub(super) fn accepts(&self, meta: DmabufMeta) -> bool {
        !self.disabled
            && self
                .selected
                .as_ref()
                .is_some_and(|caps| caps.accepts(meta))
    }

    pub(super) fn lost(&mut self, request: u64) -> bool {
        if request != self.serial || self.offer.is_none() || self.disabled {
            return false;
        }
        self.selected = None;
        self.disabled = true;
        true
    }

    #[cfg(any(feature = "browser-gpu", test))]
    pub(super) fn disable(&mut self) -> Option<FrameTransportOffer> {
        self.selected = None;
        if self.disabled {
            return None;
        }
        self.disabled = true;
        self.offer.as_ref()?;
        self.serial = self.serial.checked_add(1)?;
        self.acknowledged = None;
        let offer = FrameTransportOffer {
            request: self.serial,
            mode: FrameTransport::Rgba,
        };
        self.offer = Some(offer.clone());
        Some(offer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps() -> DmabufCaps {
        DmabufCaps {
            device_id: 512,
            modifiers: vec![0, 2],
        }
    }
    fn meta(modifier: u64) -> DmabufMeta {
        DmabufMeta {
            generation: 1,
            seq: 1,
            width: 2,
            height: 2,
            device_id: 512,
            modifier,
            stride: 8,
            offset: 0,
        }
    }
    #[test]
    fn acknowledges_only_one_offered_modifier_and_exact_request() {
        let mut state = FrameTransportState::default();
        let offer = state.offer(caps()).unwrap();
        assert!(state.offer(caps()).is_none());
        assert!(!state.accepts(meta(0)));
        let mut wrong = offer.clone();
        wrong.request += 1;
        assert_eq!(state.reply(wrong), None);
        let selected = DmabufCaps {
            device_id: 512,
            modifiers: vec![2],
        };
        assert_eq!(
            state.reply(FrameTransportOffer {
                request: offer.request,
                mode: FrameTransport::Dmabuf(selected)
            }),
            Some(true)
        );
        assert!(state.accepts(meta(2)));
        assert!(!state.accepts(meta(0)));
        let rollback = state.disable().unwrap();
        assert_eq!(state.reply(offer), Some(false)); // retired response inert
        assert!(!state.accepts(meta(2)));
        assert_eq!(state.reply(rollback), Some(false));
        assert!(state.offer(caps()).is_none());
    }
    #[test]
    fn producer_loss_is_current_and_permanent() {
        let mut state = FrameTransportState::default();
        let offer = state.offer(caps()).unwrap();
        assert!(!state.lost(offer.request + 1));
        assert!(state.lost(offer.request));
        assert!(state.offer(caps()).is_none());
        assert!(!state.accepts(meta(0)));
    }
}
