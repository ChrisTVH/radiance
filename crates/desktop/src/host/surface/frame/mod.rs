//! Browser frame presentation on Iced's own renderer.
#[cfg(feature = "browser-gpu")]
mod gpu;
mod stream;

#[cfg(test)]
use iced::widget::image::Handle;
use iced::{Rectangle, Renderer, Size, advanced::image};
use iced_runtime::image::Allocation;
pub(crate) use stream::{Slot, StreamFrame};

#[derive(Clone, Debug)]
pub(crate) enum DisplayedFrame {
    Image(Allocation),
    Stream(StreamFrame),
}

impl PartialEq for DisplayedFrame {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Image(a), Self::Image(b)) => a.handle().id() == b.handle().id(),
            (Self::Stream(a), Self::Stream(b)) => a.id() == b.id(),
            (Self::Image(a), Self::Stream(b)) | (Self::Stream(b), Self::Image(a)) => {
                b.handle().is_some_and(|h| a.handle().id() == h.id())
            }
        }
    }
}

impl DisplayedFrame {
    #[cfg(test)]
    pub(crate) fn handle(&self) -> &Handle {
        match self {
            Self::Image(allocation) => allocation.handle(),
            Self::Stream(frame) => frame.handle().expect("RGBA fixture frame"),
        }
    }

    #[cfg(feature = "browser-gpu")]
    pub(crate) fn direct_ticket(&self) -> Option<u64> {
        match self {
            Self::Stream(frame) if frame.is_direct() => Some(frame.ticket()),
            _ => None,
        }
    }

    #[cfg(feature = "browser-gpu")]
    pub(crate) fn failed_direct_ticket(&self) -> Option<u64> {
        match self {
            Self::Stream(frame) if frame.is_direct() && frame.status() == Some(false) => {
                Some(frame.ticket())
            }
            _ => None,
        }
    }

    pub(crate) fn size(&self) -> Size<u32> {
        match self {
            Self::Image(allocation) => allocation.size(),
            Self::Stream(frame) => frame.size(),
        }
    }

    pub(super) fn draw(
        &self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        clip: Rectangle,
        opacity: f32,
    ) {
        match self {
            Self::Image(allocation) => {
                use image::Renderer as _;
                renderer.draw_image(
                    image::Image::new(allocation.handle())
                        .opacity(opacity)
                        .snap(true),
                    bounds,
                    clip,
                );
            }
            Self::Stream(frame) => frame.draw(renderer, bounds, clip, opacity, false),
        }
    }
}
