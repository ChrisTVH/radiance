//! Shared logical chrome geometry for layout and offscreen transition targets.
use iced::Size;

pub(super) const HEADER_HEIGHT: u16 = 36;
pub(super) const TOOLBAR_HEIGHT: u16 = 34;
pub(super) const TOOLBAR_TEXT_HEIGHT: u16 = 18;
pub(super) const TOOLBAR_VERTICAL_PADDING: u16 = (TOOLBAR_HEIGHT - TOOLBAR_TEXT_HEIGHT) / 2;
pub(super) const VIEWER_GAP: u16 = 8;
pub(super) const ACCENT_WIDTH: u16 = 4;
const HATCH_HEIGHT: u16 = crate::ui::components::HATCH_HEIGHT as u16;

pub(super) struct Metrics {
    pub body_padding: [u16; 2],
    pub hatch_gap: u16,
    pub web_padding: u16,
}

impl Metrics {
    pub(super) fn new(regular: bool) -> Self {
        if regular {
            Self {
                body_padding: [20, 26],
                hatch_gap: 16,
                web_padding: 19,
            }
        } else {
            Self {
                body_padding: [5, 8],
                hatch_gap: 3,
                web_padding: 8,
            }
        }
    }
}

/// The actual responsive breakpoint belongs to the whole pane, before gutters.
pub(in crate::host) fn regular(width: f32) -> bool {
    width >= 640.
}

/// Exact target content allocation, excluding the permanent Iced chrome.
///
/// During a full-view transition, the displayed pane is between two actual
/// allocations. The native page is resized to its final allocation before
/// the animation starts, not to the intermediate visible pane.
pub(in crate::host) fn page_size(pane: Size, toolbar: bool) -> Size {
    let metrics = Metrics::new(regular(pane.width));
    let [vertical, horizontal] = metrics.body_padding;
    let width = 2 * horizontal + ACCENT_WIDTH + 2 * metrics.web_padding;
    let height = 2 * vertical
        + HEADER_HEIGHT
        + HATCH_HEIGHT
        + 2 * metrics.hatch_gap
        + 2 * metrics.web_padding
        + if toolbar {
            TOOLBAR_HEIGHT + HATCH_HEIGHT + 2 * VIEWER_GAP
        } else {
            0
        };
    Size::new(
        (pane.width - f32::from(width)).max(0.),
        (pane.height - f32::from(height)).max(0.),
    )
}
