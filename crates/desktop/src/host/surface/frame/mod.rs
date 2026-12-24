//! Browser frame presentation on Iced's own renderer.
mod stream;

use iced::{Rectangle, Renderer, Size, advanced::image, widget::image::Handle};
use iced_runtime::image::Allocation;
pub(crate) use stream::{Slot, StreamFrame};

#[derive(Clone, Debug)]
pub(crate) enum DisplayedFrame {
    Image(Allocation),
    Stream(StreamFrame),
}

impl PartialEq for DisplayedFrame {
    fn eq(&self, other: &Self) -> bool {
        self.handle().id() == other.handle().id()
    }
}

impl DisplayedFrame {
    pub(crate) fn handle(&self) -> &Handle {
        match self {
            Self::Image(allocation) => allocation.handle(),
            Self::Stream(frame) => frame.handle(),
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
